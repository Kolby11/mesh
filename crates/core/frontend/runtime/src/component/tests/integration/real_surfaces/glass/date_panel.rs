use super::*;

const WIDTH: u32 = 2880;
const HEIGHT: u32 = 100;

fn open_panel(component: &mut FrontendSurfaceComponent) -> ChildSurfaceRequest {
    paint(component, WIDTH, HEIGHT);
    press(component, "glassCalendar", WIDTH, HEIGHT);
    let mut requests = component.child_surface_requests();
    assert_eq!(requests.len(), 1, "the clock opens one combined panel");
    requests.remove(0)
}

fn text_of(component: &FrontendSurfaceComponent, class: &str) -> String {
    first_node_by_class(component.last_tree.as_ref().unwrap(), class)
        .unwrap_or_else(|| panic!("missing .{class}"))
        .attributes
        .get(Prop::Content)
        .cloned()
        .unwrap_or_default()
}

fn has_text(component: &FrontendSurfaceComponent, value: &str) -> bool {
    rendered_text(component).iter().any(|text| text == value)
}

fn call(component: &mut FrontendSurfaceComponent, name: &str) -> Vec<CoreRequest> {
    let key = reference(component, name);
    let tree = component.last_tree.take().unwrap();
    let requests = component.call_node_handler(&tree, &key, "click", &[]).unwrap();
    component.last_tree = Some(tree);
    paint(component, WIDTH, HEIGHT);
    requests
}

#[test]
fn clock_opens_one_panel_with_notifications_beside_the_month() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let mut component = host("glass-bar");
    paint(&mut component, WIDTH, HEIGHT);
    assert!(
        first_node_with_ref(component.last_tree.as_ref().unwrap(), "notificationsTrigger")
            .is_none(),
        "notifications live in the date panel, not behind a second trigger"
    );
    update(
        &mut component,
        "mesh.notifications",
        serde_json::json!({"available": true, "dnd": false, "dnd_until": 0, "notifications": []}),
    );
    let request = open_panel(&mut component);
    assert!(request.content_size.0 >= 700, "{:?}", request.content_size);
    assert!(request.content_size.1 >= 500, "{:?}", request.content_size);
    preview(&mut component, WIDTH, HEIGHT, "date-panel-empty");

    for label in ["No Notifications", "Clear", "Today", "No Events", "Add World Clocks…"] {
        assert!(has_text(&component, label), "{label}: {:?}", rendered_text(&component));
    }
    assert!(!text_of(&component, "date-weekday").starts_with("!!"));
    assert!(!text_of(&component, "date-full").is_empty());
    let tree = component.last_tree.as_ref().unwrap();
    let today = first_node_by_class(tree, "cal-today").expect("today is marked");
    assert_eq!((today.layout.width, today.layout.height), (30.0, 30.0));
    let notices = first_node_by_class(tree, "notice-column").unwrap().layout;
    let side = first_node_by_class(tree, "date-side").unwrap().layout;
    assert!(notices.x + notices.width <= side.x, "columns sit side by side");
    assert!(notices.width > side.width, "notifications take the wider column");
    let grid_bottom = first_node_by_class(tree, "cal-month").unwrap().layout;
    let panel = first_node_by_class(tree, "date-panel").unwrap().layout;
    assert!(
        grid_bottom.y + grid_bottom.height < panel.y + panel.height,
        "the month grid fits inside the panel"
    );

    let current = text_of(&component, "cal-month-label");
    call(&mut component, "calendarNext");
    let next = text_of(&component, "cal-month-label");
    assert_ne!(current, next);
    assert!(first_node_by_class(component.last_tree.as_ref().unwrap(), "cal-today").is_none());
    call(&mut component, "calendarPrevious");
    assert_eq!(text_of(&component, "cal-month-label"), current);
}

#[test]
fn date_panel_lists_and_clears_notifications() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let mut component = host("glass-bar");
    update(
        &mut component,
        "mesh.notifications",
        serde_json::json!({"available": true, "dnd": false, "dnd_until": 0, "notifications": [
            {"id": 7, "app_name": "Mail", "summary": "Lunch?", "body": "Noon at the usual place",
             "actions": [{"key": "reply", "label": "Reply"}]}
        ]}),
    );
    open_panel(&mut component);
    preview(&mut component, WIDTH, HEIGHT, "date-panel-list");
    assert!(has_text(&component, "Lunch?"));
    assert!(has_text(&component, "Reply"));
    assert!(!has_text(&component, "No Notifications"));
    let tree = component.last_tree.as_ref().unwrap();
    let clear = first_node_by_class(tree, "notice-clear").unwrap();
    let key = clear.mesh_key().unwrap().to_owned();
    let tree = component.last_tree.take().unwrap();
    let requests = component.call_node_handler(&tree, &key, "click", &[]).unwrap();
    assert!(
        requests.iter().any(|request| service_request_parts(request)
            .is_some_and(|(service, method, _)| service == "mesh.notifications" && method == "clear")),
        "{requests:?}"
    );
}

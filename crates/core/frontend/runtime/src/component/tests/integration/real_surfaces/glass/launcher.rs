use super::*;

fn drawer() -> FrontendSurfaceComponent {
    let mut component = host("glass-dock");
    paint(&mut component, 1920, 180);
    update(&mut component, "mesh.apps", glass_apps_payload(4, 300));
    paint(&mut component, 1920, 180);
    press(&mut component, "glassLauncher", 1920, 180);
    mesh_core_scripting::clock::sleep(Duration::from_millis(600));
    paint(&mut component, 1920, 180);
    component
}

fn key(component: &mut FrontendSurfaceComponent, key: &str) -> Vec<CoreRequest> {
    component
        .handle_input(
            &theme(),
            1920,
            180,
            ComponentInput::KeyPressed {
                key: key.into(),
                modifiers: Default::default(),
            },
        )
        .unwrap()
}

fn search(component: &mut FrontendSurfaceComponent, text: &str) {
    component
        .handle_input(
            &theme(),
            1920,
            180,
            ComponentInput::TextInput { text: text.into() },
        )
        .unwrap();
    paint(component, 1920, 180);
}

fn assert_result(component: &FrontendSurfaceComponent, class: &str, index: usize) {
    let mut entries = Vec::new();
    collect_class_token_nodes(component.last_tree.as_ref().unwrap(), class, &mut entries);
    assert_eq!(component.focused_key.as_deref(), entries[index].mesh_key());
}

#[test]
fn launcher_search_enter_activates_first_filtered_result() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let mut component = drawer();
    search(&mut component, "tion 2");
    let requests = key(&mut component, "Enter");
    assert!(
        requests.iter().any(|request| matches!(
            request, CoreRequest::ServiceCall { interface, command, payload, .. }
            if interface == "mesh.apps" && command == "activate" && payload["id"] == "app-2"
        )),
        "{requests:?}"
    );
}

#[test]
fn launcher_tab_enters_filtered_results() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let mut component = drawer();
    search(&mut component, "tion 2");
    key(&mut component, "Tab");
    assert_result(&component, "cell", 0);
    key(&mut component, "Tab");
    assert_result(&component, "cell", 1);
    key(&mut component, "ArrowDown");
    assert_result(&component, "cell", 6);
    key(&mut component, "ArrowLeft");
    assert_result(&component, "cell", 5);
    key(&mut component, "ArrowUp");
    assert_result(&component, "cell", 0);
}

fn switch_view(component: &mut FrontendSurfaceComponent, index: usize) {
    let tree = component.last_tree.take().unwrap();
    let mut views = Vec::new();
    collect_class_token_nodes(&tree, "view", &mut views);
    let id = views[index].mesh_key().unwrap();
    component
        .call_node_handler(&tree, id, "click", &[])
        .unwrap();
    component.last_tree = Some(tree);
    paint(component, 1920, 180);
}

#[test]
fn launcher_switch_keeps_large_results_windowed_and_unscaled() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let mut component = drawer();
    for (index, body, class, limit) in [(0, "app-list", "app", 12), (1, "app-grid", "cell", 25)] {
        switch_view(&mut component, index);
        let root = component.last_tree.as_ref().unwrap();
        let results = first_node_by_class(root, body).unwrap();
        let transform = &results.computed_style.transform;
        assert_eq!((transform.scale_y, transform.translate_y), (1.0, 0.0));
        let mut items = Vec::new();
        collect_class_token_nodes(root, class, &mut items);
        assert!(
            (1..=limit).contains(&items.len()),
            "{class}: {}",
            items.len()
        );
        assert!(items.iter().all(|n| n.paint_geometry.is_none()));
    }
}

#[test]
fn launcher_list_arrows_scroll_and_enter_activates_selected_result() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let mut component = drawer();
    switch_view(&mut component, 0);
    search(&mut component, "tion 2");
    let search_key = component.focused_key.clone();
    key(&mut component, "ArrowDown");
    assert_result(&component, "app", 0);
    key(&mut component, "ArrowUp");
    assert_eq!(component.focused_key, search_key);
    key(&mut component, "Tab");
    assert_result(&component, "app", 0);
    for _ in 0..6 {
        key(&mut component, "ArrowDown");
        paint(&mut component, 1920, 180);
    }
    component.advance_scroll_animations(std::time::Instant::now() + Duration::from_secs(1));
    paint(&mut component, 1920, 180);
    let results = first_node_by_class(component.last_tree.as_ref().unwrap(), "results").unwrap();
    let scrolled = results.resolved_scroll_metrics().y > 0.0;
    let requests = key(&mut component, "Enter");
    assert!(
        requests.iter().any(|request| matches!(
            request, CoreRequest::ServiceCall { interface, command, payload, .. }
            if interface == "mesh.apps" && command == "activate" && payload["id"] == "app-25"
        )),
        "{requests:?}"
    );
    assert!(scrolled);
}

#[test]
fn launcher_empty_search_does_not_activate() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let mut component = drawer();
    search(&mut component, "no matching app");
    let requests = key(&mut component, "Enter");
    assert!(!requests.iter().any(|request| matches!(
        request, CoreRequest::ServiceCall { interface, command, .. }
        if interface == "mesh.apps" && command == "activate"
    )));
    assert!(!component.child_surface_requests().is_empty());
}

fn shift_tab(component: &mut FrontendSurfaceComponent) {
    component
        .handle_input(
            &theme(),
            1920,
            180,
            ComponentInput::KeyPressed {
                key: "Tab".into(),
                modifiers: KeyModifiers {
                    shift: true,
                    ..Default::default()
                },
            },
        )
        .unwrap();
}

#[test]
fn launcher_reverse_tab_stays_in_drawer_and_reaches_layout_buttons() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let mut component = drawer();
    let search = component.focused_key.clone();
    shift_tab(&mut component);
    assert_result(&component, "view", 1);
    shift_tab(&mut component);
    assert_result(&component, "view", 0);
    key(&mut component, "Enter");
    paint(&mut component, 1920, 180);
    assert!(first_node_by_class(component.last_tree.as_ref().unwrap(), "app-list").is_some());
    key(&mut component, "Tab");
    assert_result(&component, "view", 1);
    key(&mut component, "Tab");
    assert_eq!(component.focused_key, search);
    search_empty_and_cycle(&mut component);
}

fn search_empty_and_cycle(component: &mut FrontendSurfaceComponent) {
    search(component, "nothing matches here");
    let field = component.focused_key.clone();
    key(component, "Tab");
    assert_result(component, "view", 0);
    shift_tab(component);
    assert_eq!(component.focused_key, field);
    key(component, "Escape");
    paint(component, 1920, 180);
    assert_eq!(
        component.focused_key.as_deref(),
        first_node_with_ref(component.last_tree.as_ref().unwrap(), "glassLauncher").unwrap().mesh_key()
    );
}

use super::*;
use crate::component::catalog::FrontendCatalog;
use mesh_core_diagnostics::Diagnostics;
use mesh_core_frontend::compile_frontend_module;
use mesh_core_frontend_shell_adapter::{ComponentContext, SESSION_LOCK_INTERFACE};

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 800;

fn mount_lock_screen() -> FrontendSurfaceComponent {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../..")
        .canonicalize()
        .unwrap()
        .join("modules/frontend/lock-screen");
    let manifest = mesh_core_module::manifest::load_canonical_manifest(&dir)
        .unwrap()
        .manifest;
    let compiled = compile_frontend_module(&manifest, &dir).unwrap();
    let mut entries = HashMap::new();
    entries.insert(
        "@mesh/lock-screen".to_string(),
        FrontendCatalogEntry {
            module_dir: dir.clone(),
            compiled: compiled.clone().into(),
        },
    );
    let mut interfaces = mesh_core_frontend_shell_adapter::builtin_interface_catalog();
    interfaces.register_provider(mesh_core_service::InterfaceProvider {
        interface: SESSION_LOCK_INTERFACE.into(),
        version: Some("1.0".into()),
        base_module: None,
        provider_module: "@mesh/shell".into(),
        backend_name: "Shell Session Lock".into(),
        priority: 200,
    });
    let mut locale = mesh_core_locale::LocaleEngine::new("en");
    let catalog: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("config/i18n/en.json")).unwrap())
            .unwrap();
    locale.load_module_catalog(
        "@mesh/lock-screen",
        mesh_core_locale::compile_catalog("en", &catalog),
    );
    let mut component = FrontendSurfaceComponent::new_for_test(
        compiled,
        dir,
        FrontendCatalog {
            modules: entries,
            ..Default::default()
        },
        interfaces,
        test_settings_store(),
    )
    .with_instance_id("@mesh/lock-screen#default");
    component.locale = locale.snapshot();
    component
        .mount(ComponentContext {
            component_id: "@mesh/lock-screen".into(),
            surface_id: "@mesh/lock-screen#default".into(),
            diagnostics: Diagnostics::new("@mesh/lock-screen".to_string()),
        })
        .unwrap();
    component.visible = true;
    component
}

fn lock_state(overrides: serde_json::Value) -> serde_json::Value {
    let mut state = serde_json::json!({
        "available": true,
        "unavailable_reason": null,
        "phase": "locked",
        "failures": 0,
        "retry_after_ms": 0,
        "last_error": null,
        "caps_lock": false,
        "keyboard_layout": "English (US)",
        "fallback": false,
        "user": { "name": "ada", "real_name": "Ada Lovelace", "avatar": null },
    });
    for (key, value) in overrides.as_object().unwrap() {
        state[key] = value.clone();
    }
    state
}

fn publish(component: &mut FrontendSurfaceComponent, state: serde_json::Value) {
    component
        .handle_service_event(&ServiceEvent::Updated {
            service: SESSION_LOCK_INTERFACE.into(),
            source_module: "@mesh/shell".into(),
            payload: state,
        })
        .unwrap();
}

fn paint(component: &mut FrontendSurfaceComponent) -> String {
    let mut pixels = PixelBuffer::new(WIDTH, HEIGHT);
    component
        .paint_raster(
            &default_theme(),
            SurfaceExtent::unpadded(WIDTH, HEIGHT),
            &mut pixels,
            1.0,
        )
        .unwrap();
    rendered_text(component).join("\n")
}

#[test]
fn lock_screen_shows_the_user_and_states_its_errors() {
    let mut component = mount_lock_screen();
    publish(&mut component, lock_state(serde_json::json!({})));
    let text = paint(&mut component);
    assert!(text.contains("Ada Lovelace"), "{text}");
    assert!(
        text.contains("AL"),
        "initials stand in for a missing avatar: {text}"
    );
    assert!(!text.contains("Caps Lock"), "{text}");

    publish(
        &mut component,
        lock_state(serde_json::json!({
            "failures": 1,
            "last_error": "wrong_password",
            "caps_lock": true,
        })),
    );
    let text = paint(&mut component);
    assert!(text.contains("Wrong password"), "{text}");
    assert!(text.contains("Caps Lock is on"), "{text}");

    publish(
        &mut component,
        lock_state(
            serde_json::json!({ "failures": 4, "retry_after_ms": 2000, "last_error": "wrong_password" }),
        ),
    );
    let text = paint(&mut component);
    assert!(text.contains("Try again in 2 s"), "{text}");
}

#[test]
fn forest_variant_shows_the_login_name_and_the_keyboard_layout_code() {
    let mut component = mount_lock_screen();
    component.settings_json = serde_json::json!({ "props": { "global": { "forest": true } } });
    component.runtimes.lock().unwrap().clear();
    component.init_root_runtime().unwrap();
    for (layout, label) in [
        ("English (US)", "en"),
        ("Slovak (QWERTY)", "sk"),
        ("Esperanto (legacy)", "esperanto (legacy)"),
    ] {
        publish(
            &mut component,
            lock_state(serde_json::json!({ "keyboard_layout": layout })),
        );
        let text = paint(&mut component);
        assert!(text.lines().any(|line| line == label), "{layout}: {text}");
        assert!(text.lines().any(|line| line == "ada"), "{text}");
    }
}

#[test]
fn the_field_shows_a_length_and_the_button_submits_without_a_password() {
    use mesh_core_frontend_shell_adapter::ShellComponent;

    let mut component = mount_lock_screen();
    publish(&mut component, lock_state(serde_json::json!({})));
    assert!(
        component.set_secret_length(3).unwrap().is_none(),
        "nothing is laid out yet"
    );
    paint(&mut component);
    assert!(component.set_secret_length(3).unwrap().is_some());
    paint(&mut component);
    let value = |component: &FrontendSurfaceComponent| {
        let tree = component.last_tree.as_ref().unwrap();
        let field = first_node_with_ref(tree, "field").unwrap();
        assert_eq!(field.tag, "input");
        field
            .attributes
            .get(mesh_core_elements::Prop::Value)
            .map(|value| value.to_string())
            .unwrap_or_default()
    };
    assert_eq!(value(&component), "•••");

    let submit = {
        let tree = component.last_tree.as_ref().unwrap();
        first_node_with_class_token(tree, "submit")
            .expect("a submit button")
            .event_handlers
            .get("click")
            .expect("it submits")
            .clone()
    };
    let requests = component.call_handler_target(&submit, &[]).unwrap();
    assert!(
        requests.iter().any(|request| matches!(
            request,
            CoreRequest::ServiceCall { interface, command, payload, .. }
                if interface == SESSION_LOCK_INTERFACE
                    && command == "authenticate"
                    && !payload.to_string().contains('•')
        )),
        "the button submits what the shell holds: {requests:?}"
    );

    component.set_secret_length(0).unwrap();
    paint(&mut component);
    assert_eq!(value(&component), "");
}

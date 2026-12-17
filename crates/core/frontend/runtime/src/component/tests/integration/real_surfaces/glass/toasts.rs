use super::*;
use mesh_core_scripting::clock::ManualClock;

const WIDTH: u32 = 520;
const HEIGHT: u32 = 700;
const SURFACE: &str = "@mesh/glass-notifications";

fn toast_host() -> FrontendSurfaceComponent {
    let mut catalog = GlassCatalog::new();
    let dir = root().join("modules/frontend/glass-notifications");
    let manifest = mesh_core_module::manifest::load_canonical_manifest(&dir)
        .unwrap()
        .manifest;
    let compiled = compile_frontend_module(&manifest, &dir).unwrap();
    catalog.entries.insert(
        SURFACE.into(),
        FrontendCatalogEntry {
            module_dir: dir.clone(),
            compiled: compiled.into(),
        },
    );
    let strings: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("config/i18n/en.json")).unwrap())
            .unwrap();
    catalog.locale.load_module_catalog(
        SURFACE,
        mesh_core_locale::compile_catalog("en", &strings),
    );
    catalog.mount("glass-notifications")
}

fn notification(id: u64, summary: &str, body: &str, actions: bool) -> serde_json::Value {
    let actions = if actions {
        serde_json::json!([{"key": "reply", "label": "Reply"}])
    } else {
        serde_json::json!([])
    };
    serde_json::json!({
        "id": id, "app_name": "notification.py", "app_icon": "", "image": "",
        "summary": summary, "body": body, "urgency": 1, "actions": actions,
        "time": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs(),
        "popup": true
    })
}

fn publish(component: &mut FrontendSurfaceComponent, items: &[serde_json::Value]) -> Vec<CoreRequest> {
    component
        .handle_service_event(&ServiceEvent::Updated {
            service: "mesh.notifications".into(),
            source_module: "@test/glass-services".into(),
            payload: serde_json::json!({"available": true, "dnd": false, "notifications": items}),
        })
        .unwrap()
}

fn has_class(node: &WidgetNode, class: &str) -> bool {
    node.attributes
        .get(Prop::Class)
        .is_some_and(|value| value.split_whitespace().any(|token| token == class))
}

fn collect_slots<'a>(node: &'a WidgetNode, slots: &mut Vec<&'a WidgetNode>) {
    if has_class(node, "toast-slot") {
        slots.push(node);
    }
    for child in node.children.iter() {
        collect_slots(child, slots);
    }
}

/// One stacked toast, top to bottom.
#[derive(Clone, Debug)]
struct Toast {
    summary: String,
    /// Layout top of the stack slot.
    top: f32,
    height: f32,
    /// The slot's slide between stack positions.
    slide: f32,
    /// The card's own entrance or exit offset.
    lift: f32,
    opacity: f32,
    leaving: bool,
}

fn cards(component: &FrontendSurfaceComponent) -> Vec<Toast> {
    let mut slots = Vec::new();
    collect_slots(component.last_tree.as_ref().unwrap(), &mut slots);
    slots
        .into_iter()
        .map(|slot| {
            let card = first_node_by_class(slot, "toast").unwrap();
            let mut text = Vec::new();
            collect_text_content(first_node_by_class(card, "toast-summary").unwrap(), &mut text);
            Toast {
                summary: text.concat(),
                top: slot.layout.y,
                height: card.layout.height,
                slide: slot.computed_style.transform.translate_y,
                lift: card.computed_style.transform.translate_y,
                opacity: card.computed_style.opacity,
                leaving: has_class(card, "toast-leaving"),
            }
        })
        .collect()
}

/// One frame at 60 Hz on the held clock.
const FRAME: Duration = Duration::from_millis(16);

/// Paint and run due script tasks for `ms`, the way the shell loop does,
/// one frame per [`FRAME`] of held time.
fn run_for(component: &mut FrontendSurfaceComponent, clock: &ManualClock, ms: u64) -> Vec<CoreRequest> {
    let mut requests = Vec::new();
    let mut elapsed = Duration::ZERO;
    loop {
        requests.extend(component.tick().unwrap());
        paint(component, WIDTH, HEIGHT);
        if elapsed >= Duration::from_millis(ms) {
            return requests;
        }
        clock.advance(FRAME);
        elapsed += FRAME;
    }
}

/// (elapsed ms, toast) for the toast showing `summary`, sampled every frame
/// for `ms` starting with the current frame.
fn sample(
    component: &mut FrontendSurfaceComponent,
    clock: &ManualClock,
    summary: &str,
    ms: u64,
) -> Vec<(u128, Toast)> {
    let mut curve = Vec::new();
    let mut elapsed = Duration::ZERO;
    loop {
        component.tick().unwrap();
        paint(component, WIDTH, HEIGHT);
        if let Some(card) = cards(component).iter().find(|toast| toast.summary == summary) {
            curve.push((elapsed.as_millis(), card.clone()));
        }
        if elapsed >= Duration::from_millis(ms) {
            return curve;
        }
        clock.advance(FRAME);
        elapsed += FRAME;
    }
}

#[test]
fn toasts_drop_from_the_top_and_stack_newest_first() {
    // Frames land exactly one FRAME apart however slowly the test runs, so
    // the drop, slide and fade are sampled at the same points every time.
    let clock = ManualClock::hold();
    let mut component = toast_host();
    let first = notification(1, "Notification", "Notification", false);
    let mut requests = publish(&mut component, std::slice::from_ref(&first));
    requests.extend(component.settle_effects_offscreen().unwrap());
    assert!(
        requests.iter().any(|request| matches!(request, CoreRequest::ShowSurface { surface_id } if surface_id == SURFACE)),
        "{requests:?}"
    );
    let drop = sample(&mut component, &clock, "Notification", 700);
    let (_, entering) = &drop[0];
    assert!(entering.lift < -40.0 && entering.opacity < 0.3, "a new toast starts above its slot and transparent");
    assert!(
        drop.windows(2).take(6).all(|pair| pair[1].1.lift > pair[0].1.lift),
        "and drops down over several frames"
    );
    let settled = cards(&component);
    assert!(settled[0].lift.abs() < 0.5 && settled[0].opacity > 0.99, "{settled:?}");

    let text = rendered_text(&component);
    for expected in ["notification.py", "Just now", "Notification"] {
        assert!(text.iter().any(|text| text == expected), "missing {expected}: {text:?}");
    }
    let tree = component.last_tree.as_ref().unwrap();
    let card = first_node_by_class(tree, "toast").unwrap();
    assert_eq!(card.layout.width, 440.0);
    assert_eq!(card.computed_style.border_radius.top_left, 28.0);
    let close = first_node_by_class(tree, "toast-close").unwrap();
    assert_eq!(close.attributes.text(Prop::AriaLabel), Some("Dismiss notification"));
    // The script slides toasts by heights it derives from the stylesheet.
    assert_eq!(settled[0].height, 104.0);

    let second = notification(2, "Second", "", true);
    publish(&mut component, &[second, first.clone()]);
    let push = sample(&mut component, &clock, "Notification", 700);
    let stacked = cards(&component);
    assert_eq!(stacked.iter().map(|toast| toast.summary.as_str()).collect::<Vec<_>>(), ["Second", "Notification"]);
    assert_eq!(stacked[0].height, 122.0);
    let moved = stacked[1].top - settled[0].top;
    assert_eq!(moved, 132.0, "{stacked:?}");
    assert_eq!(push[0].1.slide, -moved, "the pushed toast is first drawn where it was");
    assert!(
        push.iter().any(|(_, toast)| toast.slide < -10.0 && toast.slide > -moved + 10.0),
        "then slides down to its new slot"
    );
    assert!(stacked.iter().all(|toast| toast.slide.abs() < 0.5 && toast.opacity > 0.99), "{stacked:?}");

    publish(&mut component, std::slice::from_ref(&first));
    let leave = sample(&mut component, &clock, "Second", 250);
    let leaving = cards(&component);
    assert_eq!(leaving.len(), 2, "a dismissed toast keeps its slot while it leaves");
    assert!(leaving[0].leaving && !leaving[1].leaving, "{leaving:?}");
    assert!(leave[0].1.opacity > 0.8, "{leave:?}");
    assert!(leave.last().unwrap().1.opacity < 0.2 && leave.last().unwrap().1.lift < -15.0, "it rises and fades out");

    let close_up = sample(&mut component, &clock, "Notification", 600);
    let remaining = cards(&component);
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].summary, "Notification");
    assert_eq!(remaining[0].top, settled[0].top);
    assert!(
        close_up.iter().any(|(_, toast)| toast.slide > 10.0),
        "the remaining toast slides up into the freed slot"
    );
    assert!(remaining[0].slide.abs() < 0.5, "{remaining:?}");

    let mut requests = publish(&mut component, &[]);
    requests.extend(component.settle_effects_offscreen().unwrap());
    requests.extend(run_for(&mut component, &clock, 500));
    assert!(cards(&component).is_empty());
    assert!(
        requests.iter().any(|request| matches!(request, CoreRequest::HideSurface { surface_id } if surface_id == SURFACE)),
        "{requests:?}"
    );
}

fn publish_diagnostics(
    component: &mut FrontendSurfaceComponent,
    issues: serde_json::Value,
) -> Vec<CoreRequest> {
    let errors = issues.as_array().map_or(0, Vec::len);
    component
        .handle_service_event(&ServiceEvent::Updated {
            service: "mesh.diagnostics".into(),
            source_module: "@mesh/shell".into(),
            payload: serde_json::json!({
                "available": true,
                "issues": issues,
                "error_count": errors,
                "warning_count": 0,
                "total": errors,
                "revision": errors.to_string(),
                "reveal_request": null,
            }),
        })
        .unwrap()
}

#[test]
fn a_new_shell_error_toasts_and_details_opens_settings_on_it() {
    let clock = ManualClock::hold();
    let mut component = toast_host();
    publish(&mut component, &[]);
    let issue_id = "@mesh/glass-widgets|@mesh/glass-widgets#default|frontend-runtime:render";
    let issue = serde_json::json!({
        "id": issue_id,
        "module_id": "@mesh/glass-widgets",
        "module_name": "Glass widgets",
        "instance_id": "@mesh/glass-widgets#default",
        "severity": "error",
        "category": "runtime",
        "title": "Glass widgets ran into a problem",
        "summary": "main.mesh:7: attempt to index nil with 'temp'",
        "detail": "frontend runtime '@mesh/glass-widgets#default' failed during render: …",
        "source_path": null,
        "first_seen": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs(),
    });
    let mut requests = publish_diagnostics(&mut component, serde_json::json!([issue]));
    requests.extend(component.settle_effects_offscreen().unwrap());
    assert!(
        requests.iter().any(|request| matches!(request, CoreRequest::ShowSurface { surface_id } if surface_id == SURFACE)),
        "{requests:?}"
    );
    run_for(&mut component, &clock, 50);
    let toasts = cards(&component);
    assert_eq!(toasts.len(), 1, "{toasts:?}");
    assert_eq!(toasts[0].summary, "Glass widgets ran into a problem");
    let text = rendered_text(&component);
    assert!(text.iter().any(|line| line == "main.mesh:7: attempt to index nil with 'temp'"), "{text:?}");
    assert!(text.iter().any(|line| line == "Details"), "{text:?}");

    // A republished list with the same issue does not toast it twice.
    publish_diagnostics(&mut component, serde_json::json!([issue]));
    run_for(&mut component, &clock, 50);
    assert_eq!(cards(&component).len(), 1);

    let toast_id = format!("diagnostic:{issue_id}");
    let mut requests = component
        .call_namespaced_handler("onAction", &[toast_id.into(), "details".into()])
        .unwrap();
    requests.extend(component.settle_effects_offscreen().unwrap());
    requests.extend(run_for(&mut component, &clock, 50));
    assert!(
        requests.iter().any(|request| matches!(
            request,
            CoreRequest::ServiceCall { interface, command, payload, .. }
                if interface == "mesh.diagnostics" && command == "reveal" && payload["id"] == issue_id
        )),
        "{requests:?}"
    );
    assert!(
        requests.iter().any(|request| matches!(request, CoreRequest::ShowSurface { surface_id } if surface_id == "@mesh/settings")),
        "{requests:?}"
    );

    // Resolution clears the issue, and a recurrence toasts again.
    publish_diagnostics(&mut component, serde_json::json!([]));
    run_for(&mut component, &clock, 400);
    assert!(cards(&component).is_empty());
    publish_diagnostics(&mut component, serde_json::json!([issue]));
    run_for(&mut component, &clock, 50);
    assert_eq!(cards(&component).len(), 1);
}

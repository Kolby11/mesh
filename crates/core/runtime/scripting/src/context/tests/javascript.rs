use super::super::*;
use mesh_core_capability::CapabilitySet;
use mesh_core_elements::VariableStore;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

fn mount(source: &str, capabilities: &[&str]) -> Result<ScriptContext, ScriptError> {
    let component = mesh_core_component::parser::parse_component(&format!(
        "<template><text>{{model}}</text></template><script lang=\"ts\">{source}</script>"
    ))
    .unwrap();
    let mut ctx = ScriptContext::new("@test/js-services", CapabilitySet::from_ids(capabilities.iter().copied()))
        .unwrap();
    ctx.set_interface_catalog(super::common::audio_catalog());
    ctx.execute_javascript_component(component.script.as_ref().unwrap(), &[])?;
    Ok(ctx)
}

fn model(ctx: &ScriptContext) -> Value {
    ctx.state.get("model").unwrap_or(Value::Null)
}

fn later(ms: u64) -> Instant {
    Instant::now() + Duration::from_millis(ms)
}

const READ_CONTROL: &[&str] = &["service.audio.read", "service.audio.control"];

#[test]
fn service_state_reaches_the_model_and_methods_become_proxy_calls() {
    let mut ctx = mount(
        r#"
        const audio = mesh.use("mesh.audio@>=1.0");
        let model = { percent: audio.percent ?? -1, available: audio.available, result: "" };
        function onUpdate(): void {
            model = { ...model, percent: audio.percent, available: audio.available };
        }
        function onResult(id: number, result: { status?: string; ok?: boolean }) {
            model = { ...model, result: result.status ?? String(result.ok) };
        }
        function dispatch(action: string) {
            if (action === "louder") audio.set_volume("default", 55);
        }
        "#,
        READ_CONTROL,
    )
    .unwrap();
    assert_eq!(model(&ctx)["percent"], json!(-1));
    assert_eq!(model(&ctx)["available"], json!(false));

    ctx.apply_service_payload("audio", &json!({"percent": 42, "available": true}));
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(model(&ctx)["percent"], json!(42));
    assert_eq!(model(&ctx)["available"], json!(true));

    ctx.call_handler("dispatch", &[json!("louder")]).unwrap();
    let events = ctx.drain_published_events();
    let call = events
        .iter()
        .find(|event| event.channel == "mesh.audio.set_volume")
        .expect("set_volume is published as a proxy call");
    assert_eq!(call.payload, json!({"device_id": "default", "percent": 55}));
    let call_id = call.call_id.expect("proxy calls carry a call id");

    assert!(ctx.complete_service_call(call_id, "ok", json!({"ok": true})));
    let due = ctx.next_task_deadline().expect("the awaiting result task is due");
    assert!(ctx.run_due_tasks(due).is_empty());
    assert_eq!(model(&ctx)["result"], json!("ok"));
}

#[test]
fn timers_repeat_until_cancelled_and_one_shots_fire_once() {
    let mut ctx = mount(
        r#"
        let model = { ticks: 0, once: 0 };
        const ticker = mesh.every(100, () => { model.ticks++; });
        mesh.after(50, () => { model.once++; });
        function dispatch() { mesh.cancel(ticker); }
        "#,
        &[],
    )
    .unwrap();
    assert_eq!(ctx.pending_task_count(), 2);
    // A rescheduled interval is due 100 ms after it fires, so each step runs
    // exactly the next deadline rather than a far-future instant.
    let mut step = |ctx: &mut ScriptContext| {
        let due = ctx.next_task_deadline().expect("a timer is pending");
        assert!(ctx.run_due_tasks(due).is_empty());
    };
    step(&mut ctx);
    assert_eq!(model(&ctx), json!({"ticks": 0, "once": 1}));
    step(&mut ctx);
    assert_eq!(model(&ctx), json!({"ticks": 1, "once": 1}));
    assert_eq!(ctx.pending_task_count(), 1, "only the interval is rescheduled");
    step(&mut ctx);
    assert_eq!(model(&ctx)["ticks"], json!(2));

    ctx.call_handler("dispatch", &[]).unwrap();
    assert_eq!(ctx.pending_task_count(), 0);
    assert!(ctx.run_due_tasks(later(2_000)).is_empty());
    assert_eq!(model(&ctx)["ticks"], json!(2));
}

#[test]
fn service_events_reach_on_handlers_until_cancelled() {
    let mut ctx = mount(
        r#"
        const audio = mesh.use("mesh.audio");
        let model = { level: 0 };
        const listener = audio.on("VolumeChanged", (event: { level: number }) => {
            model = { level: event.level };
        });
        function dispatch() { mesh.cancel(listener); }
        "#,
        READ_CONTROL,
    )
    .unwrap();
    ctx.emit_interface_event("audio", "VolumeChanged", &json!({"device_id": "default", "level": 42}))
        .unwrap();
    assert_eq!(model(&ctx)["level"], json!(42));
    ctx.call_handler("dispatch", &[]).unwrap();
    ctx.emit_interface_event("audio", "VolumeChanged", &json!({"device_id": "default", "level": 7}))
        .unwrap();
    assert_eq!(model(&ctx)["level"], json!(42));
}

#[test]
fn capability_checks_still_apply_to_javascript_calls() {
    let mut ctx = mount(
        r#"
        const audio = mesh.use("mesh.audio@>=1.0");
        let model = { result: "" };
        function onResult(id: number, result: { ok: boolean; error?: string }) {
            model = { result: result.ok ? "ok" : String(result.error) };
        }
        function dispatch() { audio.set_volume("default", 10); }
        "#,
        &["service.audio.read"],
    )
    .unwrap();
    ctx.call_handler("dispatch", &[]).unwrap();
    assert!(ctx.drain_published_events().is_empty());
    assert!(model(&ctx)["result"].as_str().unwrap().contains("capability"), "{}", model(&ctx));

    let denied = mount(r#"const audio = mesh.use("mesh.audio"); let model = 0;"#, &[]);
    assert!(denied.is_err(), "reading a service needs its read capability");
}

#[test]
fn asynchronous_hooks_are_rejected() {
    let mut ctx = mount(
        r#"
        const audio = mesh.use("mesh.audio");
        let model = 0;
        async function onUpdate() { model = 1; }
        "#,
        READ_CONTROL,
    )
    .unwrap();
    ctx.apply_service_payload("audio", &json!({"percent": 5}));
    let errors = ctx.run_reactive_effects();
    assert!(
        errors.iter().any(|error| error.to_string().contains("synchronously")),
        "{errors:?}"
    );
}

#[test]
fn unimported_services_and_bad_timers_raise_in_javascript() {
    for source in [
        r#"const name = "mesh.audio"; const audio = mesh.use(name); let model = 0;"#,
        r#"let model = 0; mesh.every(1, () => {});"#,
        r#"let model = 0; mesh.after(-1, () => {});"#,
    ] {
        assert!(mount(source, READ_CONTROL).is_err(), "{source}");
    }
}

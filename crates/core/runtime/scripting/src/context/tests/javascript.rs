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
    let mut ctx = ScriptContext::new(
        "@test/js-services",
        CapabilitySet::from_ids(capabilities.iter().copied()),
    )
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
    let due = ctx
        .next_task_deadline()
        .expect("the awaiting result task is due");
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
    let step = |ctx: &mut ScriptContext| {
        let due = ctx.next_task_deadline().expect("a timer is pending");
        assert!(ctx.run_due_tasks(due).is_empty());
    };
    step(&mut ctx);
    assert_eq!(model(&ctx), json!({"ticks": 0, "once": 1}));
    step(&mut ctx);
    assert_eq!(model(&ctx), json!({"ticks": 1, "once": 1}));
    assert_eq!(
        ctx.pending_task_count(),
        1,
        "only the interval is rescheduled"
    );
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
    ctx.emit_interface_event(
        "audio",
        "VolumeChanged",
        &json!({"device_id": "default", "level": 42}),
    )
    .unwrap();
    assert_eq!(model(&ctx)["level"], json!(42));
    ctx.call_handler("dispatch", &[]).unwrap();
    ctx.emit_interface_event(
        "audio",
        "VolumeChanged",
        &json!({"device_id": "default", "level": 7}),
    )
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
    assert!(
        model(&ctx)["result"]
            .as_str()
            .unwrap()
            .contains("capability"),
        "{}",
        model(&ctx)
    );

    let denied = mount(
        r#"const audio = mesh.use("mesh.audio"); let model = 0;"#,
        &[],
    );
    assert!(
        denied.is_err(),
        "reading a service needs its read capability"
    );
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
        errors
            .iter()
            .any(|error| error.to_string().contains("synchronously")),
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

#[test]
fn javascript_optional_props_are_frozen_snapshots_and_follow_replacements() {
    let component = mesh_core_component::parser::parse_component(
        r#"<template><text>{model.label}</text></template>
        <script lang="js">
            const original = mesh.props;
            let model = { updates: 0, label: original.item?.label ?? "empty" };
            function onUpdate() {
                if (!Object.isFrozen(mesh.props) || !Object.isFrozen(mesh.props.item))
                    throw new Error("mutable props");
                model.updates++;
                model.label = mesh.props.item?.label ?? "empty";
            }
            function dispatch() {
                model.initial = original.item?.label ?? "empty";
                model.current = mesh.props.item?.label ?? "empty";
            }
        </script>"#,
    )
    .unwrap();
    let mut ctx = ScriptContext::new("@test/js-props", CapabilitySet::default()).unwrap();
    ctx.set_member_state("props", json!({})).unwrap();
    ctx.set_prop_layers(json!({"item": {"effective": null}}))
        .unwrap();
    ctx.execute_javascript_component(component.script.as_ref().unwrap(), &[])
        .unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(model(&ctx), json!({"updates": 0, "label": "empty"}));

    let props = json!({"item": {"label": "café"}});
    ctx.set_member_state("props", props.clone()).unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    ctx.set_member_state("props", props).unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    ctx.call_handler("dispatch", &[]).unwrap();
    assert_eq!(
        model(&ctx),
        json!({
            "updates": 1, "label": "café", "initial": "empty", "current": "café"
        })
    );

    ctx.set_member_state("props", json!({})).unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(model(&ctx)["label"], json!("empty"));
    assert_eq!(model(&ctx)["updates"], json!(2));
}

#[test]
fn javascript_imports_respect_scope_comments_and_formatting() {
    let mut ctx = mount(
        r#"
        // mesh.use("mesh.unavailable")
        const example = 'mesh.use("mesh.private")';
        function local(mesh) { return mesh.use("mesh.local"); }
        const audio = mesh /* host */ . use (
            "mesh.audio@>=1.0"
        );
        let model = 0;
        function onUpdate() { model = audio.percent ?? 0; }
        "#,
        READ_CONTROL,
    )
    .unwrap();
    ctx.apply_service_payload("audio", &json!({ "percent": 53 }));
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(model(&ctx), json!(53));
}

#[test]
#[ignore = "release profile for repeated QuickJS mounts and dispatch"]
fn javascript_component_profile() {
    assert!(!cfg!(debug_assertions));
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../modules/frontend/phosphor-workspace/src/components");
    for name in ["url-tool", "codepoint-reader"] {
        let source = std::fs::read_to_string(root.join(format!("{name}.mesh"))).unwrap();
        let component = mesh_core_component::parser::parse_component(&source).unwrap();
        let script = component.script.as_ref().unwrap();
        let mount = || {
            let mut ctx = ScriptContext::new("@test/js-profile", CapabilitySet::default()).unwrap();
            ctx.execute_javascript_component(script, &[]).unwrap();
            ctx
        };
        let mut ctx = mount();
        let start = Instant::now();
        for _ in 0..48 {
            drop(std::hint::black_box(mount()));
        }
        let mounts = start.elapsed();
        let actions = [json!("string with spaces"), json!("🙂")];
        let start = Instant::now();
        for i in 0..2000 {
            ctx.call_handler("dispatch", std::slice::from_ref(&actions[i % 2]))
                .unwrap();
        }
        let dispatch = start.elapsed();
        assert_eq!(model(&ctx)["input"], actions[1]);
        eprintln!(
            "{name} mounts_us={} dispatch_us={}",
            mounts.as_micros(),
            dispatch.as_micros()
        );
    }
}

#[test]
fn javascript_reassigned_lexical_handlers_publish_the_current_model() {
    let source = r#"
        let model = {step: 0};
        let dispatch = (step) => {
            model = {step};
            dispatch = (extra) => { model = {step: model.step + extra}; };
        };
    "#;
    let mut first = mount(source, &[]).unwrap();
    let mut second = mount(source, &[]).unwrap();
    first.call_handler("dispatch", &[json!(4)]).unwrap();
    first.call_handler("dispatch", &[json!(3)]).unwrap();
    second.call_handler("dispatch", &[json!(2)]).unwrap();
    assert_eq!(model(&first), json!({"step": 7}));
    assert_eq!(model(&second), json!({"step": 2}));
}

#[test]
fn javascript_prepared_imports_recheck_each_instances_grants() {
    let source = r#"const volume = mesh.use("mesh.audio"); let model = 0; function onUpdate() { model = volume.percent ?? 0; }"#;
    let mut allowed = mount(source, READ_CONTROL).unwrap();
    assert!(mount(source, &[]).is_err());
    allowed.apply_service_payload("audio", &json!({"percent": 37}));
    assert!(allowed.run_reactive_effects().is_empty());
    assert_eq!(model(&allowed), json!(37));
}

#[test]
fn javascript_dispatch_preserves_values_across_the_bridge() {
    let mut ctx = mount(
        r#"let model = [];
           const dispatch = (...args) => { model = args; };"#,
        &[],
    )
    .unwrap();
    let values = [
        json!(false),
        json!("quoted \" and \u{0} and 🙂"),
        json!(17.5),
        json!({"nested": ["ok", true]}),
        Value::Null,
    ];
    ctx.call_handler("dispatch", &values).unwrap();
    assert_eq!(model(&ctx), json!(values));
}

#[test]
#[ignore = "release profile for reactive service snapshot delivery to QuickJS"]
fn javascript_service_snapshot_profile() {
    assert!(!cfg!(debug_assertions));
    let mut ctx = mount(
        r#"const audio = mesh.use("mesh.audio@>=1.0");
           let model = null;
           function onUpdate() {
               model = [audio.percent, audio.devices?.length, audio.devices?.[0]?.name];
           }"#,
        READ_CONTROL,
    )
    .unwrap();
    for size in [1, 128] {
        let devices = (0..size)
            .map(|i| json!({"id": i, "name": format!("Output {i}"), "active": i == 0}))
            .collect::<Vec<_>>();
        let payloads = [
            json!({"percent": 1, "devices": devices}),
            json!({"percent": 2, "devices": devices}),
        ];
        for _ in 0..5 {
            let start = Instant::now();
            for i in 0..200 {
                ctx.apply_service_payload("audio", &payloads[i % 2]);
                assert!(ctx.run_reactive_effects().is_empty());
            }
            eprintln!("{size} devices, 200 updates: {:?}", start.elapsed());
            assert_eq!(model(&ctx), json!([2, size, "Output 0"]));
        }
    }
}

#[test]
#[ignore = "release profile for QuickJS model publication"]
fn javascript_list_model_profile() {
    assert!(!cfg!(debug_assertions));
    let mut ctx = mount(
        r#"
        const model = { selected: 0, rows: Array.from({length: 256}, (_, id) => ({
            id, title: "Item " + id, pinned: id % 2 === 0, progress: id / 256
        })) };
        function dispatch(action) {
            if (action === "change") model.selected++;
            if (action === "nested") model.rows[4].title = "Updated";
        }
        "#,
        &[],
    )
    .unwrap();
    let mut selected = 0;
    for action in ["idle", "change"] {
        let args = [json!(action)];
        for _ in 0..4 {
            let start = Instant::now();
            for _ in 0..100 {
                ctx.call_handler("dispatch", &args).unwrap();
            }
            let elapsed = start.elapsed();
            if action == "change" {
                selected += 100;
            }
            assert_eq!(model(&ctx)["selected"], selected);
            eprintln!("list {action} {:.3}", elapsed.as_secs_f64() * 1000.0);
        }
    }
    ctx.call_handler("dispatch", &[json!("nested")]).unwrap();
    assert_eq!(model(&ctx)["rows"][4]["title"], "Updated");
}

#[test]
fn unchanged_javascript_models_still_deliver_requests_and_nested_changes() {
    let mut ctx = mount(
        r#"
        const audio = mesh.use("mesh.audio@>=1.0");
        const model = { padding: "x".repeat(1500), rows: [{ id: 1 }] };
        function dispatch(action) {
            if (action === "change") model.rows[0].id++;
            else audio.set_volume("default", 55);
        }
        "#,
        READ_CONTROL,
    )
    .unwrap();
    for _ in 0..5 {
        ctx.call_handler("dispatch", &[json!("send")]).unwrap();
        let events = ctx.drain_published_events();
        assert_eq!(
            events
                .iter()
                .filter(|event| event.channel == "mesh.audio.set_volume")
                .count(),
            1
        );
    }
    ctx.call_handler("dispatch", &[json!("change")]).unwrap();
    assert_eq!(model(&ctx)["rows"][0]["id"], 2);
}

#[cfg(feature = "manual-clock")]
#[test]
fn date_follows_the_held_shell_clock() {
    let start = std::time::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let clock = crate::clock::ManualClock::hold_at(start);
    let mut ctx = mount(
        r#"
        let model = { now: 0, made: 0, iso: "", parsed: 0, isDate: false };
        function sample() {
            const made = new Date();
            model = {
                now: Date.now(),
                made: made.getTime(),
                iso: made.toISOString(),
                parsed: new Date(Date.UTC(2021, 0, 3)).getTime(),
                isDate: made instanceof Date && typeof Date() === "string",
            };
        }
        sample();
        function dispatch() { sample(); }
        "#,
        &[],
    )
    .unwrap();
    assert_eq!(model(&ctx)["now"], json!(1_800_000_000_000u64));
    assert_eq!(model(&ctx)["made"], json!(1_800_000_000_000u64));
    assert_eq!(model(&ctx)["iso"], json!("2027-01-15T08:00:00.000Z"));
    assert_eq!(model(&ctx)["parsed"], json!(1_609_632_000_000u64));
    assert_eq!(model(&ctx)["isDate"], json!(true));

    clock.advance(Duration::from_millis(1500));
    ctx.call_handler("dispatch", &[]).unwrap();
    assert_eq!(model(&ctx)["now"], json!(1_800_000_001_500u64));
}

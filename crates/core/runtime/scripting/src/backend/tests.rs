use super::*;
use crate::RuntimeLifecycleState;
use mesh_core_service::{
    ContractCapabilities, InterfaceArgument, InterfaceContract, InterfaceEvent,
    parse_contract_version,
};
use mlua::{Function, Table};
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

mod desktop_controls;
mod provider_recovery;
mod storage_handoff;

fn temp_storage_root(name: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "mesh-backend-storage-{name}-{}-{nanos}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_file(&root);
    root
}

fn bundled_backend_script(path: &str) -> String {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let script_path = root.join(path);
    std::fs::read_to_string(script_path).unwrap()
}

fn audio_event_registry() -> BackendEventRegistry {
    BackendEventRegistry::from_contract(&InterfaceContract {
        interface: "mesh.audio".into(),
        version: parse_contract_version("1.0").unwrap(),
        state_fields: Vec::new(),
        methods: Vec::new(),
        events: vec![InterfaceEvent {
            name: "VolumeChanged".into(),
            payload: vec![
                InterfaceArgument {
                    name: "device_id".into(),
                    arg_type: "string".into(),
                },
                InterfaceArgument {
                    name: "level".into(),
                    arg_type: "int".into(),
                },
            ],
        }],
        types: HashMap::new(),
        capabilities: ContractCapabilities::default(),
    })
}

#[test]
fn backend_errors_name_the_entrypoint_file() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.set_script_name("@test/backend/main.luau");
    let error = ctx
        .load_script("local ok = true\nerror(\"top level\")\n")
        .unwrap_err()
        .to_string();
    assert!(error.contains("@test/backend/main.luau:2: top level"), "{error}");
}

#[test]
fn loads_poll_interval_from_script() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    assert_eq!(
        ctx.session().lifecycle().state(),
        RuntimeLifecycleState::Created
    );
    ctx.load_script("function start()\nmesh.service.set_poll_interval(250)\nend")
        .unwrap();
    assert_eq!(
        ctx.session().lifecycle().state(),
        RuntimeLifecycleState::Loaded
    );
    ctx.call_init().unwrap();
    assert_eq!(
        ctx.session().lifecycle().state(),
        RuntimeLifecycleState::Running
    );
    assert_eq!(ctx.poll_interval_ms(), 250);
    ctx.call_stop().unwrap();
    assert_eq!(
        ctx.session().lifecycle().state(),
        RuntimeLifecycleState::Stopped
    );
}

#[test]
fn start_receives_backend_self_meta() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        "state = {}\n\
         function start(self)\n\
           state = { module_id = self.meta.module_id, provider_id = self.meta.provider_id, kind = self.meta.kind, diagnostics_id = self.meta.diagnostics_id }\n\
         end",
    )
    .unwrap();

    let payload = ctx.call_init().unwrap().unwrap();

    assert_eq!(
        payload.get("module_id").and_then(|v| v.as_str()),
        Some("@test/backend")
    );
    assert_eq!(
        payload.get("provider_id").and_then(|v| v.as_str()),
        Some("@test/backend")
    );
    assert_eq!(
        payload.get("kind").and_then(|v| v.as_str()),
        Some("backend")
    );
    assert_eq!(
        payload.get("diagnostics_id").and_then(|v| v.as_str()),
        Some("@test/backend")
    );
}

#[test]
fn start_receives_backend_self_storage() {
    let mut ctx = BackendScriptContext::new("@test/storage-backend");
    ctx.load_script(
        "state = {}\n\
         function start(self)\n\
           self.storage.mode = \"compact\"\n\
           self.storage.settings = { visible = true, order = { \"a\", \"b\" } }\n\
           self.storage.removed = true\n\
           self.storage.removed = nil\n\
           pcall(function() self.storage.invalid = function() return true end end)\n\
           local snapshot = self.storage:snapshot()\n\
           state = { mode = self.storage.mode, missing = self.storage.removed == nil, visible = snapshot.settings.visible }\n\
         end",
    )
    .unwrap();

    let payload = ctx.call_init().unwrap().unwrap();

    assert_eq!(
        payload.get("mode").and_then(|v| v.as_str()),
        Some("compact")
    );
    assert_eq!(payload.get("missing").and_then(|v| v.as_bool()), Some(true));
    assert_eq!(payload.get("visible").and_then(|v| v.as_bool()), Some(true));

    let diagnostics = ctx.drain_storage_diagnostics();
    assert_eq!(diagnostics.len(), 1);
    assert!(diagnostics[0].contains("unsupported storage value"));
}

#[test]
fn changed_storage_is_written_at_once_and_then_at_most_once_per_interval() {
    let root = temp_storage_root("flush-interval");
    let module = "@test/flush-interval";
    let mut ctx = BackendScriptContext::new_with_storage_root(module, root.clone());
    ctx.load_script(
        "function start(self) self.storage.count = 0 end\n\
         function on_command_count(self) self.storage.count = mesh.service.payload().count end",
    )
    .unwrap();
    ctx.call_init().unwrap();
    let stored = || {
        BackendScriptContext::new_with_storage_root(module, root.clone())
            .storage
            .lock()
            .unwrap()
            .get("count")
            .cloned()
    };
    let count = |ctx: &mut BackendScriptContext, value: i64| {
        ctx.run_command_with_result("count", &serde_json::json!({ "count": value }))
            .unwrap();
    };
    let start = std::time::Instant::now();

    assert_eq!(ctx.flush_storage_when_due(start), None);
    assert_eq!(stored(), Some(serde_json::json!(0)));

    count(&mut ctx, 1);
    let due = ctx
        .flush_storage_when_due(start + std::time::Duration::from_secs(1))
        .expect("a second write waits");
    assert_eq!(due, start + std::time::Duration::from_secs(5));
    assert_eq!(stored(), Some(serde_json::json!(0)));
    assert_eq!(ctx.flush_storage_when_due(due), None);
    assert_eq!(stored(), Some(serde_json::json!(1)));

    count(&mut ctx, 1);
    assert_eq!(
        ctx.flush_storage_when_due(due + std::time::Duration::from_millis(1)),
        None,
        "writing the stored value again changes nothing"
    );
}

#[test]
fn backend_lifecycle_reuses_self_storage_and_event_handles() {
    let mut ctx = BackendScriptContext::new_with_storage_root(
        "@test/stable-backend-self",
        temp_storage_root("stable-self"),
    );
    ctx.load_script(
        r#"
state = { events = 0 }

function start(self)
    state.self_id = tostring(self)
    state.storage_id = tostring(self.storage)
    self.storage.value = "persisted"
    self.Changed:on(function()
        state.events = state.events + 1
    end)
end

function on_poll(self)
    state.same_self = state.self_id == tostring(self)
    state.same_storage = state.storage_id == tostring(self.storage)
    state.storage_value = self.storage.value
    self.Changed:fire({})
end
"#,
    )
    .unwrap();

    ctx.call_init().unwrap();
    let payload = ctx.run_poll().unwrap().unwrap();

    assert_eq!(payload["same_self"], serde_json::json!(true));
    assert_eq!(payload["same_storage"], serde_json::json!(true));
    assert_eq!(payload["storage_value"], serde_json::json!("persisted"));
    assert_eq!(payload["events"], serde_json::json!(1));
}

#[test]
fn backend_storage_flushes_on_stop_and_loads_before_start() {
    let root = temp_storage_root("backend-flush");
    let mut writer = BackendScriptContext::new_with_storage_root("@test/storage-lifecycle", &root);
    writer
        .load_script(
            r#"
state = {}

function start(self)
    self.storage.counter = 1
end

function on_poll(self)
    self.storage.counter = 2
end

function stop(self)
    self.storage.counter = 3
end
"#,
        )
        .unwrap();

    writer.call_init().unwrap();
    writer.run_poll().unwrap();

    let mut before_flush =
        BackendScriptContext::new_with_storage_root("@test/storage-lifecycle", &root);
    before_flush
        .load_script(
            "state = {}\nfunction start(self)\nstate = { loaded = self.storage.counter }\nend",
        )
        .unwrap();
    let before_payload = before_flush.call_init().unwrap().unwrap();
    assert_eq!(before_payload.get("loaded"), None);

    writer.call_stop().unwrap();

    let mut reader = BackendScriptContext::new_with_storage_root("@test/storage-lifecycle", &root);
    reader
        .load_script(
            "state = {}\nfunction start(self)\nstate = { loaded = self.storage.counter }\nend",
        )
        .unwrap();
    let payload = reader.call_init().unwrap().unwrap();
    assert_eq!(
        payload.get("loaded").and_then(|value| value.as_i64()),
        Some(3)
    );
}

#[test]
fn backend_storage_persistence_failure_is_diagnostic_and_keeps_memory_state() {
    let root = temp_storage_root("backend-failure");
    std::fs::write(&root, "not a directory").unwrap();
    let mut ctx = BackendScriptContext::new_with_storage_root("@test/storage-failure", &root);
    ctx.load_script(
        r#"
state = {}

function start(self)
    self.storage.value = "kept"
end

function stop(self)
    state = { latest = self.storage.value }
end
"#,
    )
    .unwrap();

    ctx.call_init().unwrap();
    ctx.call_stop().unwrap();
    let payload = ctx.take_service_state_snapshot().unwrap().unwrap();

    assert_eq!(
        payload.get("latest").and_then(|value| value.as_str()),
        Some("kept")
    );
    let diagnostics = ctx.drain_storage_diagnostics();
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.contains("storage persistence failed"))
    );
}

#[test]
fn stop_hook_failure_still_flushes_storage_and_is_idempotent() {
    let root = temp_storage_root("stop-hook-failure");
    let mut ctx = BackendScriptContext::new_with_storage_root("@test/stop-hook-failure", &root);
    ctx.load_script(
        r#"
function start(self)
    self.storage.stop_count = 0
end

function stop(self)
    self.storage.stop_count = self.storage.stop_count + 1
    error("stop boom")
end
"#,
    )
    .unwrap();
    ctx.call_init().unwrap();

    let error = ctx.call_stop().unwrap_err();
    assert!(error.to_string().contains("stop boom"));
    // A second caller must not invoke authored cleanup again.
    ctx.call_stop().unwrap();
    drop(ctx);

    let mut reader = BackendScriptContext::new_with_storage_root("@test/stop-hook-failure", &root);
    reader
        .load_script("function start(self)\nstate = { stop_count = self.storage.stop_count }\nend")
        .unwrap();
    let payload = reader.call_init().unwrap().unwrap();
    assert_eq!(
        payload.get("stop_count").and_then(|value| value.as_u64()),
        Some(1)
    );
}

#[test]
fn top_level_exec_stream_is_rejected_before_start() {
    let mut ctx = BackendScriptContext::new_with_capabilities(
        "@test/load-failure",
        ["exec.argv:sh:[\"-c\",\"sleep 60\"]".to_string()],
    );
    let streams = ctx.stream_state();
    let error = ctx
        .load_script(
            "mesh.exec_stream(\"sh\", { \"-c\", \"sleep 60\" })\n\
             function start()\n\
             end",
        )
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("backend host side effects are unavailable before start(self)")
    );
    assert_eq!(streams.active_stream_count(), 0);
}

#[test]
fn top_level_service_emit_is_rejected_before_start() {
    let mut ctx = BackendScriptContext::new("@test/load-failure");
    let error = ctx
        .load_script(
            "mesh.service.emit({ available = true })\n\
             function start()\n\
             end",
        )
        .unwrap_err();

    assert!(
        error
            .to_string()
            .contains("backend host side effects are unavailable before start(self)")
    );
    assert!(ctx.take_service_state_snapshot().unwrap().is_none());
}

#[test]
fn top_level_provider_event_is_rejected_before_start() {
    let mut ctx = BackendScriptContext::new("@test/load-failure");
    ctx.set_event_registry(audio_event_registry());
    let error = ctx
        .load_script(
            "self.VolumeChanged:fire({ device_id = \"default\", level = 67 })\n\
             function start()\n\
             end",
        )
        .unwrap_err();

    assert!(
        error
            .to_string()
            .contains("backend host side effects are unavailable before start(self)")
    );
    assert!(ctx.drain_events().is_empty());
}

#[test]
fn top_level_storage_write_is_rejected_before_start() {
    let root = temp_storage_root("top-level-write");
    let mut ctx = BackendScriptContext::new_with_storage_root("@test/load-failure", &root);
    let error = ctx
        .load_script(
            "self.storage.ready = true\n\
             function start(self)\n\
               state = { ready = self.storage.ready }\n\
             end",
        )
        .unwrap_err();

    assert!(
        error
            .to_string()
            .contains("backend host side effects are unavailable before start(self)")
    );
    drop(ctx);

    let mut reader = BackendScriptContext::new_with_storage_root("@test/load-failure", &root);
    reader
        .load_script(
            "function start(self)\n\
               state = { ready = self.storage.ready }\n\
             end",
        )
        .unwrap();
    let state = reader.call_init().unwrap().unwrap();
    assert!(state.get("ready").is_none());
}

#[test]
fn stop_receives_backend_self_meta() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        "state = {}\n\
         function start(self)\n\
           state = { stopped = false }\n\
         end\n\
         function stop(self)\n\
           state = { stopped = true, stopped_kind = self.meta.kind }\n\
         end",
    )
    .unwrap();

    ctx.call_init().unwrap();
    ctx.call_stop().unwrap();
    let payload = ctx.take_service_state_snapshot().unwrap().unwrap();

    assert_eq!(payload.get("stopped").and_then(|v| v.as_bool()), Some(true));
    assert_eq!(
        payload.get("stopped_kind").and_then(|v| v.as_str()),
        Some("backend")
    );
}

#[test]
fn backend_public_function_inspection_excludes_lifecycle_hooks() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        "function start(self)\nend\n\
         function stop(self)\nend\n\
         function public_method()\nreturn { ok = true }\nend",
    )
    .unwrap();

    assert_eq!(
        ctx.public_function_names(),
        vec!["public_method".to_string()]
    );
}

#[test]
fn poll_interval_below_minimum_is_clamped() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script("function start()\nmesh.service.set_poll_interval(10)\nend")
        .unwrap();
    ctx.call_init().unwrap();
    assert_eq!(ctx.poll_interval_ms(), 50);
}

#[test]
fn poll_interval_at_minimum_is_accepted() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script("function start()\nmesh.service.set_poll_interval(50)\nend")
        .unwrap();
    ctx.call_init().unwrap();
    assert_eq!(ctx.poll_interval_ms(), 50);
}

#[test]
fn registers_handlers_from_script() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        "function start()\nend\n\
         function on_poll()\nmesh.log.info(\"polling\")\nend\n\
         function on_command_volume_up()\nmesh.log.info(\"up\")\nend",
    )
    .unwrap();
    assert!(
        ctx.ensure_lua()
            .unwrap()
            .globals()
            .get::<Function>("on_poll")
            .is_ok()
    );
    assert!(
        ctx.ensure_lua()
            .unwrap()
            .globals()
            .get::<Function>("on_command_volume_up")
            .is_ok()
    );
}

#[test]
fn mesh_service_emit_remains_compatibility_state_setter() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        "function start()\nend\nfunction on_poll()\nmesh.service.emit({ available = true, percent = 65 })\nend",
    )
    .unwrap();
    let payload = ctx.run_poll().unwrap().unwrap();
    assert_eq!(
        payload.get("available").and_then(|v| v.as_bool()),
        Some(true)
    );
    assert_eq!(payload.get("percent").and_then(|v| v.as_u64()), Some(65));
}

#[test]
fn mesh_service_emit_overrides_exported_state_for_current_callback() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        "state = { percent = 10 }\nfunction start()\nend\nfunction on_poll()\nmesh.service.emit({ percent = 65 })\nend",
    )
    .unwrap();
    let payload = ctx.run_poll().unwrap().unwrap();
    assert_eq!(payload.get("percent").and_then(|v| v.as_u64()), Some(65));
}

#[test]
fn emit_unavailable_stores_unavailable_payload() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        "function start()\nend\nfunction on_poll()\nmesh.service.emit_unavailable()\nend",
    )
    .unwrap();
    let payload = ctx.run_poll().unwrap().unwrap();
    assert_eq!(
        payload.get("available").and_then(|v| v.as_bool()),
        Some(false)
    );
    assert_eq!(
        payload.get("source_module").and_then(|v| v.as_str()),
        Some("@test/backend")
    );
}

#[test]
fn provider_self_event_handle_buffers_typed_interface_event() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.set_event_registry(audio_event_registry());
    ctx.load_script(
        "function start()\nend\nfunction on_poll(self)\nself.VolumeChanged:fire({ device_id = \"default\", level = 67 })\nend",
    )
    .unwrap();

    ctx.run_poll().unwrap();
    let events = ctx.drain_events();

    assert_eq!(events.len(), 1);
    assert_eq!(events[0].name, "VolumeChanged");
    assert_eq!(
        events[0].payload,
        serde_json::json!({ "device_id": "default", "level": 67 })
    );
}

#[test]
fn backend_event_boundary_rejects_unknown_and_malformed_events_before_queueing() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.set_event_registry(audio_event_registry());
    ctx.load_script("function start()\nend\nfunction on_poll(self)\nself.Unknown:fire({})\nend")
        .unwrap();
    assert!(ctx.run_poll().is_err());
    assert!(ctx.drain_events().is_empty());

    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.set_event_registry(audio_event_registry());
    ctx.load_script(
        "function start()\nend\nfunction on_poll(self)\nself.VolumeChanged:fire({ level = \"loud\", device_id = \"default\" })\nend",
    )
    .unwrap();
    assert!(ctx.run_poll().is_err());
    assert!(ctx.drain_events().is_empty());
}

#[test]
fn string_based_provider_event_publication_is_not_exposed() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        "function start()\nend\nfunction on_poll()\nmesh.service.emit_event(\"Changed\", {})\nend",
    )
    .unwrap();

    assert!(ctx.run_poll().is_err());
    assert!(ctx.drain_events().is_empty());
}

#[test]
fn backend_self_named_event_channel_fires_typed_event() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.set_event_registry(audio_event_registry());
    ctx.load_script(
        r#"
function start(self)
end

function on_poll(self)
    self.VolumeChanged:fire({ device_id = "default", level = 72 })
end
"#,
    )
    .unwrap();

    ctx.run_poll().unwrap();
    let events = ctx.drain_events();

    assert_eq!(events.len(), 1);
    assert_eq!(events[0].name, "VolumeChanged");
    assert_eq!(
        events[0].payload,
        serde_json::json!({ "device_id": "default", "level": 72 })
    );
}

#[test]
fn backend_self_event_unsubscribing_first_keeps_later_subscriber() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        r#"
state = { first = 0, second = 0 }

function start()
end

function on_poll(self)
    local unsubscribe = self.Changed:on(function()
        state.first = state.first + 1
    end)
    self.Changed:on(function()
        state.second = state.second + 1
    end)
    unsubscribe()
    self.Changed:fire({})
end
"#,
    )
    .unwrap();

    ctx.call_init().unwrap();
    let state = ctx.run_poll().unwrap().unwrap();

    assert_eq!(state["first"], serde_json::json!(0));
    assert_eq!(state["second"], serde_json::json!(1));
}

#[test]
fn backend_self_event_callback_failure_does_not_suppress_later_subscriber() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        r#"
state = { second = 0 }

function start()
end

function on_poll(self)
    self.Changed:on(function()
        error("first subscriber failed")
    end)
    self.Changed:on(function()
        state.second = state.second + 1
    end)
    self.Changed:fire({})
end
"#,
    )
    .unwrap();

    ctx.call_init().unwrap();
    let state = ctx.run_poll().unwrap().unwrap();
    let events = ctx.drain_events();

    assert_eq!(state["second"], serde_json::json!(1));
    assert_eq!(events.len(), 1);
}

#[test]
fn command_handler_reads_payload_via_api() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        "function start()\nend\nfunction on_command_set_volume()\nlocal p = mesh.service.payload()\nmesh.service.emit({ percent = p.percent })\nend",
    )
    .unwrap();
    let result = ctx.run_command("set-volume", &serde_json::json!({ "percent": 50 }));
    let payload = result.unwrap().unwrap();
    assert_eq!(payload.get("percent").and_then(|v| v.as_u64()), Some(50));
}

#[test]
fn backend_output_accounting_survives_repeated_snapshot_exports() {
    let mut ctx = BackendScriptContext::new("@test/snapshot-accounting");
    ctx.load_script(
        r#"
state = { data = string.rep("x", 60000) }
function start() end
function on_poll() end
"#,
    )
    .unwrap();
    ctx.call_init().unwrap();

    for iteration in 0..160 {
        let state = ctx.take_service_state_snapshot().unwrap().unwrap();
        assert_eq!(state["data"].as_str().unwrap().len(), 60000);
        ctx.run_poll()
            .unwrap_or_else(|error| panic!("poll {iteration}: {error}"));
    }
}

#[test]
fn backend_output_accounting_survives_repeated_task_completions() {
    let mut ctx = BackendScriptContext::new("@test/task-output-accounting");
    ctx.load_script(
        r#"
state = { data = string.rep("x", 60000) }
function start() end
function on_command_read()
    task.sleep(0)
    return { data = state.data }
end
"#,
    )
    .unwrap();
    ctx.call_init().unwrap();

    for iteration in 0..160 {
        assert!(matches!(
            ctx.run_command_with_result("read", &serde_json::json!({}))
                .unwrap(),
            BackendCommandRun::Suspended { .. }
        ));
        let run = ctx.run_due_tasks(std::time::Instant::now());
        assert!(
            run.errors.is_empty(),
            "iteration {iteration}: {:?}",
            run.errors
        );
        assert_eq!(run.commands.len(), 1);
        let outcome = run.commands.into_iter().next().unwrap().1.unwrap();
        assert!(outcome.error.is_none());
        assert_eq!(outcome.result["data"].as_str().unwrap().len(), 60000);
        assert!(run.state.is_some());
    }
}

#[test]
fn backend_output_accounting_includes_resumed_command_results() {
    let mut ctx = BackendScriptContext::new("@test/task-output-limit");
    ctx.load_script(
        r#"
function start() end
function on_command_read()
    task.sleep(0)
    charge_output()
    return { ok = true }
end
"#,
    )
    .unwrap();
    ctx.call_init().unwrap();
    let resources = ctx.session().resources().clone();
    let output_limit = resources.config().output_budget as usize;
    let lua = ctx.ensure_lua().unwrap();
    lua.globals()
        .set(
            "charge_output",
            lua.create_function(move |_, ()| {
                resources
                    .reserve_output(output_limit - 1)
                    .map_err(|error| mlua::Error::external(error.to_string()))
            })
            .unwrap(),
        )
        .unwrap();
    ctx.run_command_with_result("read", &serde_json::json!({}))
        .unwrap();
    let run = ctx.run_due_tasks(std::time::Instant::now());
    assert!(run.errors.is_empty(), "{:?}", run.errors);
    let error = run.commands.into_iter().next().unwrap().1.unwrap_err();
    assert!(matches!(
        error,
        BackendScriptError::CommandResultConversionFailed { .. }
    ));
    assert!(error.to_string().contains("output budget exceeded"));
    assert!(run.state.is_none());
}

#[test]
fn backend_state_snapshot_reads_top_level_state() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        "state = { available = false }\n\
         function start()\nstate = { available = true, percent = 65 }\nend",
    )
    .unwrap();

    let payload = ctx.call_init().unwrap().unwrap();

    assert_eq!(
        payload.get("available").and_then(|v| v.as_bool()),
        Some(true)
    );
    assert_eq!(payload.get("percent").and_then(|v| v.as_u64()), Some(65));
}

#[test]
fn blob_handles_in_state_must_be_registered_and_live_with_the_provider() {
    use mesh_core_resources::blob::lookup_blob;
    let mut ctx = BackendScriptContext::new("@test/blobs");
    ctx.load_script(
        r#"
        function start()
            local icon = mesh.blob.put({ 255, 0, 0, 255 }, "image/x-mesh-rgba8", { width = 1, height = 1 })
            state = { icon = icon, again = mesh.blob.put(buffer.fromstring("\255\0\0\255"), "image/x-mesh-rgba8", { width = 1, height = 1 }) }
        end
        function on_poll()
            state = { icon = "mesh-blob:sha256-" .. string.rep("0", 64) }
        end
        "#,
    )
    .unwrap();
    let state = ctx.call_init().unwrap().unwrap();
    let handle = state["icon"].as_str().unwrap().to_owned();
    assert_eq!(state["again"], state["icon"], "content-addressed");
    assert_eq!(lookup_blob(&handle).unwrap().bytes().as_ref(), [255, 0, 0, 255]);

    let error = ctx.run_poll().unwrap_err().to_string();
    assert!(error.contains("has not registered"), "{error}");
    assert!(lookup_blob(&handle).is_some(), "a rejected snapshot changes nothing");

    drop(ctx);
    assert!(lookup_blob(&handle).is_none(), "provider teardown releases its blobs");
}

#[test]
fn blob_put_retypes_host_registered_bytes_without_reading_them() {
    use mesh_core_resources::blob::{BlobFormat, RawPixelLayout, lookup_blob};
    let mut ctx = BackendScriptContext::new("@test/blob-records");
    ctx.load_script(
        r#"
        function start() end
        function on_command_show()
            local record = mesh.service.payload().record
            state = { image = mesh.blob.put(record, "image/x-mesh-rgb8", { width = 2, height = 2, stride = 8 }) }
        end
        "#,
    )
    .unwrap();
    let bytes = ctx
        .blob_owner()
        .put(BlobFormat::Bytes, (0..14).collect())
        .unwrap();
    let state = ctx
        .run_command(
            "show",
            &serde_json::json!({ "record": { "blob": &*bytes, "len": 14 } }),
        )
        .unwrap()
        .unwrap();
    let image = lookup_blob(state["image"].as_str().unwrap()).unwrap();
    assert_eq!(
        image.format(),
        BlobFormat::Raw {
            layout: RawPixelLayout::Rgb8,
            width: 2,
            height: 2,
            stride: 8,
        }
    );
    assert_eq!(image.bytes().len(), 14);
}

#[test]
fn blob_put_rejects_bad_bytes_and_formats() {
    let mut ctx = BackendScriptContext::new("@test/blob-errors");
    ctx.load_script(
        r#"
        function start()
            local results = {}
            for _, case in {
                { { 256 }, "image/png" },
                { "x", "image/gif" },
                { "abc", "image/x-mesh-rgb8" },
                { "ab", "image/x-mesh-rgb8", { width = 1, height = 1 } },
                { 42, "image/png" },
            } do
                local ok, message = pcall(mesh.blob.put, case[1], case[2], case[3])
                results[#results + 1] = if ok then "ok" else tostring(message)
            end
            state = { results = results }
        end
        "#,
    )
    .unwrap();
    let state = ctx.call_init().unwrap().unwrap();
    let results: Vec<_> = state["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_owned())
        .collect();
    for (result, expected) in results.iter().zip([
        "must be an integer in 0..=255",
        "unsupported blob MIME type",
        "requires width and height",
        "needs at least 3",
        "must be a string, buffer or byte array",
    ]) {
        assert!(result.contains(expected), "{result} lacks {expected}");
    }
}

#[test]
fn backend_state_snapshot_updates_after_poll() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        "state = { tick = 0 }\n\
         function start()\nend\n\
         function on_poll()\nstate = { tick = state.tick + 1 }\nend",
    )
    .unwrap();

    ctx.call_init().unwrap();
    let payload = ctx.run_poll().unwrap().unwrap();

    assert_eq!(payload.get("tick").and_then(|v| v.as_u64()), Some(1));
}

#[test]
fn backend_state_snapshot_updates_after_command() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        "state = { percent = 0 }\n\
         function start()\nend\n\
         function on_command_set_volume()\n\
           local payload = mesh.service.payload()\n\
           state = { percent = payload.percent }\n\
         end",
    )
    .unwrap();

    ctx.call_init().unwrap();
    let payload = ctx
        .run_command("set-volume", &serde_json::json!({ "percent": 72 }))
        .unwrap()
        .unwrap();

    assert_eq!(payload.get("percent").and_then(|v| v.as_u64()), Some(72));
}

#[test]
fn shell_theme_backend_accepts_current_payload() {
    let script = bundled_backend_script("tests/fixtures/shell-theme/src/main.luau");
    let mut ctx = BackendScriptContext::new("@mesh/shell-theme");
    ctx.load_script(&script).unwrap();
    ctx.call_init().unwrap();

    let payload = ctx
        .run_command(
            "set-current",
            &serde_json::json!({
                "current": "mesh-default-light",
                "is_dark": false,
                "themes": [
                    { "id": "mesh-default-dark", "label": "MESH Default Dark" },
                    { "id": "mesh-default-light", "label": "MESH Default Light" },
                    { "id": "gruvbox-dark", "label": "Gruvbox Dark" }
                ],
                "available": [
                    "mesh-default-dark",
                    "mesh-default-light",
                    "gruvbox-dark"
                ]
            }),
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        payload.get("current").and_then(|v| v.as_str()),
        Some("mesh-default-light")
    );
    assert_eq!(
        payload.get("is_dark").and_then(|v| v.as_bool()),
        Some(false)
    );
    assert_eq!(
        payload
            .get("themes")
            .and_then(|value| value.as_array())
            .map(Vec::len),
        Some(3)
    );
    assert_eq!(
        payload
            .get("available")
            .and_then(|value| value.as_array())
            .map(Vec::len),
        Some(3)
    );
}

#[test]
fn shell_theme_backend_initializes_from_configured_current_theme() {
    let script = bundled_backend_script("tests/fixtures/shell-theme/src/main.luau");
    let mut ctx = BackendScriptContext::new_with_settings(
        "@mesh/shell-theme",
        serde_json::json!({ "__shell": { "theme": "mesh-default-light" } }),
    );
    ctx.load_script(&script).unwrap();

    let payload = ctx.call_init().unwrap().unwrap();

    assert_eq!(
        payload.get("current").and_then(|v| v.as_str()),
        Some("mesh-default-light")
    );
    assert_eq!(
        payload.get("is_dark").and_then(|v| v.as_bool()),
        Some(false)
    );
}

#[test]
fn shell_theme_backend_treats_tokyo_night_as_dark() {
    let script = bundled_backend_script("tests/fixtures/shell-theme/src/main.luau");
    let mut ctx = BackendScriptContext::new_with_settings(
        "@mesh/shell-theme",
        serde_json::json!({
            "__shell": {
                "theme": "tokyo-night",
                "theme_color_scheme": "dark"
            }
        }),
    );
    ctx.load_script(&script).unwrap();

    let payload = ctx.call_init().unwrap().unwrap();

    assert_eq!(
        payload.get("current").and_then(|v| v.as_str()),
        Some("tokyo-night")
    );
    assert_eq!(payload.get("is_dark").and_then(|v| v.as_bool()), Some(true));
}

#[test]
fn shell_theme_backend_does_not_infer_darkness_from_theme_id() {
    let script = bundled_backend_script("tests/fixtures/shell-theme/src/main.luau");
    let mut ctx = BackendScriptContext::new_with_settings(
        "@mesh/shell-theme",
        serde_json::json!({
            "__shell": {
                "theme": "custom-dark-looking-name",
                "theme_color_scheme": "light"
            }
        }),
    );
    ctx.load_script(&script).unwrap();

    let payload = ctx.call_init().unwrap().unwrap();

    assert_eq!(
        payload.get("current").and_then(|v| v.as_str()),
        Some("custom-dark-looking-name")
    );
    assert_eq!(
        payload.get("is_dark").and_then(|v| v.as_bool()),
        Some(false)
    );
}

#[test]
fn shell_theme_backend_preserves_shell_authored_dark_state() {
    let script = bundled_backend_script("tests/fixtures/shell-theme/src/main.luau");
    let mut ctx = BackendScriptContext::new("@mesh/shell-theme");
    ctx.load_script(&script).unwrap();
    ctx.call_init().unwrap();

    let payload = ctx
        .run_command(
            "set-current",
            &serde_json::json!({
                "current": "custom-dark-theme",
                "theme_id": "custom-dark-theme",
                "is_dark": true,
            }),
        )
        .unwrap()
        .unwrap();

    assert_eq!(
        payload.get("current").and_then(|v| v.as_str()),
        Some("custom-dark-theme")
    );
    assert_eq!(payload.get("is_dark").and_then(|v| v.as_bool()), Some(true));
}

#[test]
fn bundled_audio_provider_exports_state() {
    let script = bundled_backend_script("../../../../modules/backend/pipewire-audio/src/main.luau");
    let mut ctx = BackendScriptContext::new("@mesh/pipewire-audio");
    ctx.load_script(&script).unwrap();

    let payload = ctx.call_init().unwrap().unwrap();

    assert_eq!(
        payload.get("available").and_then(|v| v.as_bool()),
        Some(false)
    );
    assert_eq!(payload.get("percent").and_then(|v| v.as_u64()), Some(0));
    assert_eq!(payload.get("muted").and_then(|v| v.as_bool()), Some(false));
    assert!(
        payload.get("source_module").is_none(),
        "provider-authored source identity must not be public state"
    );
}

#[test]
fn bundled_network_provider_exports_state() {
    let script = bundled_backend_script("tests/fixtures/networkmanager-network/src/main.luau");
    let mut ctx = BackendScriptContext::new("@mesh/networkmanager");
    ctx.load_script(&script).unwrap();

    let payload = ctx.call_init().unwrap().unwrap();

    assert_eq!(
        payload.get("available").and_then(|v| v.as_bool()),
        Some(false)
    );
    assert_eq!(
        payload.get("wifi_enabled").and_then(|v| v.as_bool()),
        Some(false)
    );
    let exported_state = ctx
        .ensure_lua()
        .unwrap()
        .globals()
        .get::<Table>("state")
        .unwrap();
    assert!(exported_state.get::<Table>("connections").is_ok());
    assert!(exported_state.get::<Table>("devices").is_ok());
    assert!(exported_state.get::<Table>("networks").is_ok());
    assert!(
        payload.get("source_module").is_none(),
        "provider-authored source identity must not be public state"
    );
}

#[test]
fn bundled_device_provider_normalizes_linux_system_information() {
    let script = bundled_backend_script("../../../../modules/backend/device-info/src/main.luau");
    let mut ctx = BackendScriptContext::new_with_capabilities(
        "@mesh/device-info",
        [
            "exec.argv:printenv:[\"XDG_CURRENT_DESKTOP\"]".to_string(),
            "exec.argv:printenv:[\"DESKTOP_SESSION\"]".to_string(),
            "exec.argv:lspci:[]".to_string(),
        ],
    );
    ctx.load_script(&script).unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(
            r#"
mesh.exec = function(program, args)
    if program == "uname" and args[1] == "-r" then
        return { success = true, stdout = "6.8.0-mesh\n" }
    elseif program == "uname" and args[1] == "-m" then
        return { success = true, stdout = "x86_64\n" }
    elseif program == "uname" and args[1] == "-s" then
        return { success = true, stdout = "Linux\n" }
    elseif program == "hostname" then
        return { success = true, stdout = "mesh-host\n" }
    elseif program == "printenv" then
        return { success = true, stdout = args[1] == "XDG_CURRENT_DESKTOP" and "GNOME\n" or "" }
    elseif program == "cat" and args[1] == "/etc/os-release" then
        return { success = true, stdout = "NAME=Ubuntu\nVERSION_ID=\"24.04\"\n" }
    elseif program == "cat" and args[1] == "/proc/cpuinfo" then
        return { success = true, stdout = "model name : MESH CPU 9000\n" }
    elseif program == "cat" and args[1] == "/proc/meminfo" then
        return { success = true, stdout = "MemTotal:       8388608 kB\n" }
    elseif program == "cat" and args[1] == "/proc/uptime" then
        return { success = true, stdout = "12345.67 67890.12\n" }
    elseif program == "lspci" then
        return { success = true, stdout = "00:02.0 VGA compatible controller: Advanced GPU\n" }
    end
    return { success = false, stdout = "" }
end
mesh.read_file = function(path)
    if path == "/etc/os-release" then
        return { success = true, contents = "NAME=Ubuntu\nVERSION_ID=\"24.04\"\n" }
    elseif path == "/proc/cpuinfo" then
        return { success = true, contents = "model name : MESH CPU 9000\n" }
    elseif path == "/proc/meminfo" then
        return { success = true, contents = "MemTotal:       8388608 kB\n" }
    elseif path == "/proc/uptime" then
        return { success = true, contents = "12345.67 67890.12\n" }
    end
    return { success = false }
end
"#,
        )
        .exec()
        .unwrap();

    let payload = ctx.call_init().unwrap().unwrap();

    assert_eq!(
        payload.get("available").and_then(|v| v.as_bool()),
        Some(true)
    );
    assert_eq!(
        payload.get("hostname").and_then(|v| v.as_str()),
        Some("mesh-host")
    );
    assert_eq!(
        payload.get("os_name").and_then(|v| v.as_str()),
        Some("Ubuntu")
    );
    assert_eq!(
        payload.get("os_version").and_then(|v| v.as_str()),
        Some("24.04")
    );
    assert_eq!(
        payload.get("kernel").and_then(|v| v.as_str()),
        Some("6.8.0-mesh")
    );
    assert_eq!(
        payload.get("architecture").and_then(|v| v.as_str()),
        Some("x86_64")
    );
    assert_eq!(
        payload.get("desktop").and_then(|v| v.as_str()),
        Some("GNOME")
    );
    assert_eq!(
        payload.get("processor").and_then(|v| v.as_str()),
        Some("MESH CPU 9000")
    );
    assert_eq!(
        payload.get("memory_total_bytes").and_then(|v| v.as_u64()),
        Some(8 * 1024 * 1024 * 1024)
    );
    assert_eq!(
        payload.get("graphics").and_then(|v| v.as_str()),
        Some("Advanced GPU")
    );
    assert_eq!(
        payload.get("uptime_seconds").and_then(|v| v.as_u64()),
        Some(12345)
    );
    assert_eq!(ctx.poll_interval_ms(), 30000);
}

#[test]
fn root_disk_reports_application_capacity_separately_from_reserved_bytes() {
    let source = bundled_backend_script("../../../../modules/backend/proc-system/src/main.luau");
    let lua = mlua::Lua::new();
    lua.load(&source).exec().unwrap();
    lua.load(r#"
        mesh = {
            read_file = function() return {success = false} end,
            service = {set_poll_interval = function() end},
            exec = function(program, args)
                assert(program == "df" and #args == 3 and args[1] == "-B1"
                    and args[2] == "--output=size,used,avail" and args[3] == "/")
                return {success = success, stdout = output}
            end,
        }
        success = true
        output = "size used avail\n  1000 800 50\n"
        start()
        assert(state.disk_total == 1000 and state.disk_used == 800 and state.disk_available == 50)
        success = false
        output = "size used avail\n  2500 400 1500\n"
        for i = 1, 100 do on_poll() end
        assert(state.disk_total == 1000 and state.disk_available == 50)
        success = true
        output = "size used avail\n  1000 990 -10\n"
        for i = 1, 100 do on_poll() end
        assert(state.disk_available == 0 and state.disk_used == 990)
    "#).exec().unwrap();
}

#[test]
fn processor_clock_averages_only_valid_reported_frequencies() {
    let lua = mlua::Lua::new();
    lua.load(bundled_backend_script("../../../../modules/backend/proc-system/src/main.luau"))
        .exec()
        .unwrap();
    lua.load(r#"
        mesh = {
            read_file = function(path)
                return {success = path == "/proc/cpuinfo" and text ~= nil, contents = text}
            end,
            exec = function() return {success = false} end,
        }
        text = "cpu MHz\t: 1000.25\ncpu MHz : 0\ncpu MHz : bad\ncpu MHz : 3000.75\n"
        on_poll()
        assert(state.cpu_frequency_mhz == 2000.5)
        text = "processor : 0\nBogoMIPS : 1234\n"
        on_poll()
        assert(state.cpu_frequency_mhz == nil)
        text = nil
        on_poll()
        assert(state.cpu_frequency_mhz == nil)
    "#).exec().unwrap();
}

#[test]
fn graphics_readings_follow_the_busiest_awake_adapter_without_waking_others() {
    let lua = mlua::Lua::new();
    lua.load(bundled_backend_script("../../../../modules/backend/proc-system/src/main.luau"))
        .exec()
        .unwrap();
    lua.load(r#"
        files = {
            ["/sys/class/drm/card0/device/gpu_busy_percent"] = "12\n",
            ["/sys/class/drm/card0/device/power/runtime_status"] = "active\n",
            ["/sys/class/drm/card0/device/mem_info_vram_used"] = "100\n",
            ["/sys/class/drm/card0/device/mem_info_vram_total"] = "400\n",
            ["/sys/class/drm/card0/device/hwmon/hwmon3/temp1_input"] = "48000\n",
            ["/sys/class/drm/card1/device/power/runtime_status"] = "suspended\n",
            ["/sys/class/drm/card1/device/gpu_busy_percent"] = "90\n",
            ["/sys/class/drm/card1/device/mem_info_vram_used"] = "7000\n",
            ["/sys/class/drm/card1/device/mem_info_vram_total"] = "8000\n",
            ["/sys/class/drm/card1/device/hwmon/hwmon5/temp1_input"] = "61500\n",
            ["/sys/class/drm/card2/device/power/runtime_status"] = "active\n",
        }
        woken = {}
        mesh = {
            read_file = function(path)
                local card = path:match("^/sys/class/drm/(card%d)/device/")
                local status = card and files["/sys/class/drm/" .. card .. "/device/power/runtime_status"]
                if status and status:find("suspended", 1, true) and not path:find("runtime_status", 1, true) then
                    woken[#woken + 1] = path
                end
                return {success = files[path] ~= nil, contents = files[path]}
            end,
            exec = function() return {success = false} end,
            service = {set_poll_interval = function() end},
        }
        start()
        assert(#woken == 0, woken[1])
        assert(state.gpu == 12 and state.gpu_memory_used == 100 and state.gpu_memory_total == 400)
        assert(state.gpu_temperature == 48)

        files["/sys/class/drm/card1/device/power/runtime_status"] = "active\n"
        on_poll()
        assert(state.gpu == 90 and state.gpu_memory_used == 7000 and state.gpu_memory_total == 8000)
        assert(state.gpu_temperature == 61.5)

        files["/sys/class/drm/card1/device/gpu_busy_percent"] = "250\n"
        files["/sys/class/drm/card1/device/mem_info_vram_used"] = "9000\n"
        files["/sys/class/drm/card1/device/hwmon/hwmon5/temp1_input"] = nil
        on_poll()
        assert(state.gpu == 100 and state.gpu_memory_used == nil and state.gpu_memory_total == nil)
        assert(state.gpu_temperature == nil)

        files["/sys/class/drm/card0/device/power/runtime_status"] = "suspended\n"
        files["/sys/class/drm/card1/device/power/runtime_status"] = "suspended\n"
        woken = {}
        on_poll()
        assert(#woken == 0, woken[1])
        assert(state.gpu == nil and state.gpu_temperature == nil and state.gpu_memory_total == nil)

        files = {}
        start()
        assert(state.gpu == nil and state.available == false)
    "#).exec().unwrap();
}

#[test]
fn swap_samples_distinguish_zero_capacity_from_unknown() {
    let lua = mlua::Lua::new();
    lua.load(bundled_backend_script("../../../../modules/backend/proc-system/src/main.luau"))
        .exec()
        .unwrap();
    lua.load(r#"
        mesh = {
            read_file = function(path)
                return {success = path == "/proc/meminfo", contents = mem}
            end,
            exec = function() return {success = false} end,
        }
        local function check(text, total, used)
            mem = text
            on_poll()
            assert(state.swap_total == total and state.swap_used == used)
        end
        check("SwapTotal: 1024 kB\nSwapFree: 256 kB", 1048576, 786432)
        check("SwapTotal: 1024 kB\nSwapFree: 1024 kB", 1048576, 0)
        check("SwapTotal: 0 kB\nSwapFree: 0 kB", 0, 0)
        check("SwapTotal: 1024 kB", nil, nil)
        check("SwapTotal: 1024 kB\nSwapFree: 1025 kB", nil, nil)
    "#).exec().unwrap();
}

#[test]
fn bundled_system_provider_uses_elapsed_time_between_network_samples() {
    let mut ctx = BackendScriptContext::new("@mesh/proc-system");
    ctx.load_script(&bundled_backend_script(
        "../../../../modules/backend/proc-system/src/main.luau",
    ))
    .unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(
            r#"
uptime = 100
received = 1000
sent = 2000
mesh.exec = function() return { success = false } end
mesh.read_file = function(path)
    if path == "/proc/uptime" and uptime then
        return { success = true, contents = tostring(uptime) .. " 0\n" }
    elseif path == "/proc/net/dev" and received then
        local counters = string.format("\neth0: %d 0 0 0 0 0 0 0 %d\n", received, sent)
        return { success = true, contents = counters .. (extra or "") }
    end
    return { success = false }
end
"#,
        )
        .exec()
        .unwrap();
    ctx.call_init().unwrap();
    let lua = ctx.ensure_lua().unwrap().clone();
    lua.load("uptime = 102; received = nil").exec().unwrap();
    ctx.run_poll().unwrap();
    lua.load("uptime = nil; received = 1400; sent = 2800")
        .exec()
        .unwrap();
    ctx.run_poll().unwrap();
    lua.load("uptime = 108; received = 1800; sent = 2400")
        .exec()
        .unwrap();
    let payload = ctx.run_poll().unwrap().unwrap();
    assert_eq!(payload["net_rx"].as_f64(), Some(100.0));
    assert_eq!(payload["net_tx"].as_f64(), Some(50.0));
    assert_eq!(payload["uptime"].as_f64(), Some(108.0));
    let samples = payload["net_history"].as_array().unwrap();
    assert_eq!(samples.len(), 1);
    assert_eq!(samples[0]["uptime"].as_f64(), Some(108.0));
    assert_eq!(samples[0]["rx"].as_f64(), Some(100.0));
    assert_eq!(samples[0]["tx"].as_f64(), Some(50.0));
    let scenarios = [
        (r"uptime = 110; received = 1900; sent = 2440; extra = '\nwg0: 90000 0 0 0 0 0 0 0 80000\n'", 50.0, 20.0),
        (r"uptime = 112; received = 2000; sent = 2500; extra = '\nwg0: 90600 0 0 0 0 0 0 0 80400\n'", 350.0, 230.0),
        (r"uptime = 114; received = 2100; sent = 2540; extra = ''", 50.0, 20.0),
        (r"uptime = 116; received = 5; sent = 2600", 0.0, 30.0),
        (r"uptime = 1; received = 20; sent = 30", 0.0, 0.0),
    ];
    for (sample, rx, tx) in scenarios {
        lua.load(sample).exec().unwrap();
        let payload = ctx.run_poll().unwrap().unwrap();
        assert_eq!(payload["net_rx"].as_f64(), Some(rx), "{sample}");
        assert_eq!(payload["net_tx"].as_f64(), Some(tx), "{sample}");
    }
    lua.load(r#"
        assert(state.net_history == nil)
        for i = 1, 35 do
            uptime += 1
            received += i
            sent += i * 2
            on_poll()
        end
        assert(#state.net_history == 30)
        for i, point in state.net_history do
            assert(point.uptime == i + 6 and point.rx == i + 5 and point.tx == 2 * (i + 5))
        end
        on_poll()
        assert(#state.net_history == 30 and state.net_history[1].uptime == 7)
    "#).exec().unwrap();
}

#[test]
fn bundled_idle_provider_prefers_wayland_and_releases_without_a_stop_hook() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let wakes = Arc::new(AtomicUsize::new(0));
    let count = wakes.clone();
    let request = IdleInhibition::new(move || {
        count.fetch_add(1, Ordering::Relaxed);
    });
    let observer = Arc::downgrade(&request);
    let mut ctx = BackendScriptContext::new_with_capabilities(
        "@test/idle-native",
        ["wayland.inhibit_idle".to_string()],
    );
    ctx.set_idle_inhibition(request);
    ctx.load_script(&bundled_backend_script(
        "../../../../modules/backend/hypridle-idle/src/main.luau",
    ))
    .unwrap();
    let initial = ctx.call_init().unwrap().unwrap();
    assert_eq!(initial["inhibit_available"], true);
    assert_eq!(initial["inhibited"], false);
    let mut set = |enabled| {
        ctx.run_command_finished("set_inhibited", &serde_json::json!({ "enabled": enabled }))
            .unwrap();
        assert_eq!(observer.upgrade().unwrap().requested(), enabled);
        assert_eq!(ctx.stream_state().active_stream_count(), 0);
    };
    set(true);
    set(true);
    set(false);
    set(true);
    assert_eq!(wakes.load(Ordering::Relaxed), 3);
    ctx.call_stop().unwrap();
    assert!(observer.upgrade().is_none());
    assert_eq!(wakes.load(Ordering::Relaxed), 4);
    drop(ctx);
    assert_eq!(wakes.load(Ordering::Relaxed), 4);
}

#[test]
fn idle_provider_resumes_only_in_the_current_session_and_can_turn_it_off() {
    let request = IdleInhibition::with_previous(true, || {});
    assert!(!request.requested());
    assert_eq!(request.session_request(), None);
    let mut ctx = BackendScriptContext::new_with_capabilities(
        "@test/idle-native",
        ["wayland.inhibit_idle".to_string()],
    );
    ctx.set_idle_inhibition(request.clone());
    ctx.load_script(&bundled_backend_script(
        "../../../../modules/backend/hypridle-idle/src/main.luau",
    ))
    .unwrap();
    let initial = ctx.call_init().unwrap().unwrap();
    assert_eq!(initial["inhibited"], true);
    assert_eq!(request.session_request(), Some(true));
    assert_eq!(ctx.stream_state().active_stream_count(), 0);
    ctx.run_command_finished("set_inhibited", &serde_json::json!({ "enabled": false }))
        .unwrap();
    assert_eq!(request.session_request(), Some(false));
    assert!(!request.resume());
}

#[test]
fn idle_inhibition_needs_an_explicit_grant_and_a_live_compositor() {
    for (granted, supported) in [(false, true), (true, false), (true, true)] {
        let mut ctx = BackendScriptContext::new_with_capabilities(
            "@test/inhibit",
            granted.then(|| "wayland.inhibit_idle".to_string()),
        );
        if supported {
            ctx.set_idle_inhibition(IdleInhibition::with_previous(true, || {}));
        }
        ctx.load_script(
            r#"
            state = {}
            function start(self)
                state.available = mesh.wayland_can_inhibit_idle()
                state.resumed = mesh.wayland_resume_idle_inhibition()
                state.accepted = mesh.wayland_inhibit_idle(true)
                state.malformed = pcall(mesh.wayland_inhibit_idle, "false")
            end
            "#,
        )
        .unwrap();
        let state = ctx.call_init().unwrap().unwrap();
        assert_eq!(state["available"], granted && supported);
        assert_eq!(state["resumed"], granted && supported);
        assert_eq!(state["accepted"], granted && supported);
        assert_eq!(state["malformed"], false);
    }
}

#[test]
fn bundled_idle_provider_preserves_replacement_stream_and_retries_failed_spawn() {
    let mut ctx = BackendScriptContext::new("@mesh/hypridle-idle");
    ctx.load_script(&bundled_backend_script(
        "../../../../modules/backend/hypridle-idle/src/main.luau",
    ))
    .unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(
            r#"
launches = 0
closed_id = nil
spawn_fails = false
mesh.service.can_exec = function() return true end
mesh.service.has_capability = function() return true end
mesh.write_file = function() return { success = true } end
mesh.exec = function() return { success = true } end
mesh.exec_stream = function(program)
    launches += 1
    return not spawn_fails and { id = launches, program = program }
end
mesh.close_stream = function(stream)
    closed_id = stream.id
    return true
end
"#,
        )
        .exec()
        .unwrap();
    ctx.call_init().unwrap();
    assert!(ctx.has_stream_event_handler());
    ctx.run_command_finished("set_managed", &serde_json::json!({ "enabled": true }))
        .unwrap();
    ctx.run_poll().unwrap();
    ctx.run_command_finished(
        "set_timeout",
        &serde_json::json!({ "kind": "dim", "minutes": 2 }),
    )
    .unwrap();

    ctx.run_poll().unwrap();
    let lua = ctx.ensure_lua().unwrap().clone();
    assert_eq!(lua.globals().get::<u32>("closed_id").unwrap(), 1);
    lua.load("on_stream_event(nil, { type = 'exited', stream = { id = 1, program = 'sh' } })")
        .exec()
        .unwrap();
    let current = ctx.run_poll().unwrap().unwrap();
    assert_eq!(current["running"], true);
    assert_eq!(lua.globals().get::<u32>("launches").unwrap(), 2);

    lua.load(
        "on_stream_event(nil, { type = 'exited', stream = { id = 2, program = 'sh' } }); \
         spawn_fails = true",
    )
    .exec()
    .unwrap();
    let failed = ctx.run_poll().unwrap().unwrap();
    assert_eq!(failed["running"], false);
    lua.load("spawn_fails = false").exec().unwrap();
    let retried = ctx.run_poll().unwrap().unwrap();
    assert_eq!(retried["running"], true);
    assert_eq!(lua.globals().get::<u32>("launches").unwrap(), 4);
}

#[tokio::test]
async fn bundled_idle_provider_launches_only_the_latest_managed_config() {
    let mut ctx = BackendScriptContext::new_with_capabilities(
        "@test/idle-write",
        ["exec.argv:true:[]".to_string()],
    );
    ctx.load_script(&bundled_backend_script(
        "../../../../modules/backend/hypridle-idle/src/main.luau",
    ))
    .unwrap();
    let lua = ctx.ensure_lua().unwrap().clone();
    lua.load(
        r#"
writes = {}
launches = {}
local host_exec = mesh.exec
mesh.service.can_exec = function() return true end
mesh.service.has_capability = function() return true end
mesh.write_file = function(_, contents)
    table.insert(writes, contents)
    return host_exec("true", {})
end
mesh.exec = function(_, args)
    table.insert(writes, args[4])
    return host_exec("true", {})
end
mesh.exec_stream = function(program)
    table.insert(launches, writes[#writes])
    return { id = #launches, program = program }
end
mesh.close_stream = function(_) return true end
"#,
    )
    .exec()
    .unwrap();
    ctx.call_init().unwrap();
    let enable = |ctx: &mut BackendScriptContext, value| {
        ctx.run_command_finished("set_managed", &serde_json::json!({ "enabled": value }))
            .unwrap();
    };
    let dim = |ctx: &mut BackendScriptContext, minutes| {
        ctx.run_command_finished(
            "set_timeout",
            &serde_json::json!({ "kind": "dim", "minutes": minutes }),
        )
        .unwrap();
    };
    enable(&mut ctx, true);
    assert!(ctx.run_poll().unwrap().is_none());
    dim(&mut ctx, 2);
    dim(&mut ctx, 3);
    let stale = settle(&mut ctx).await;
    assert!(stale.errors.is_empty(), "{:?}", stale.errors);
    let writes = lua.globals().get::<Table>("writes").unwrap();
    let launches = lua.globals().get::<Table>("launches").unwrap();
    assert_eq!((writes.raw_len(), launches.raw_len()), (1, 0));
    assert!(ctx.run_poll().unwrap().is_none());
    let latest = settle(&mut ctx).await;
    assert_eq!(latest.state.unwrap()["running"], true);
    assert_eq!((writes.raw_len(), launches.raw_len()), (2, 1));
    assert!(
        launches
            .get::<String>(1)
            .unwrap()
            .contains("timeout = 180\n")
    );
    dim(&mut ctx, 4);
    assert!(ctx.run_poll().unwrap().is_none());
    enable(&mut ctx, false);
    let disabled = settle(&mut ctx).await;
    assert_eq!(disabled.state.unwrap()["running"], false);
    assert_eq!((writes.raw_len(), launches.raw_len()), (3, 1));
    assert_eq!(ctx.poll_interval_ms(), 0);
}

#[test]
fn bundled_hyprland_input_preserves_signed_pointer_speed_steps() {
    let mut ctx = BackendScriptContext::new("@mesh/hyprland-input");
    ctx.load_script(&bundled_backend_script(
        "../../../../modules/backend/hyprland-input/src/main.luau",
    ))
    .unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(
            r#"
sensitivity = -0.5
mesh.socket_stream = function() return nil end
mesh.exec = function(program, args)
    if program == "sh" then
        return { success = true, stdout = "instance" }
    end
    if program == "hyprctl" and args[2] == "input:sensitivity" then
        return { success = true, stdout = string.format('{"float":%f}', sensitivity) }
    end
    return { success = false }
end
"#,
        )
        .exec()
        .unwrap();
    let initial = ctx.call_init().unwrap().unwrap();
    assert_eq!(initial["pointer_speed"].as_f64(), Some(-5.0));

    let lua = ctx.ensure_lua().unwrap().clone();
    for (sensitivity, expected) in [(-1.0, -10.0), (-0.04, 0.0), (0.5, 5.0)] {
        lua.globals().set("sensitivity", sensitivity).unwrap();
        let payload = ctx.run_poll().unwrap().unwrap();
        assert_eq!(payload["pointer_speed"].as_f64(), Some(expected));
    }
}

#[test]
fn bundled_hyprland_display_applies_layouts_in_one_eval_and_refuses_overlaps() {
    let root = temp_storage_root("hyprland display layout");
    let mut ctx = BackendScriptContext::new_with_storage_root("@mesh/hyprland-display", &root);
    ctx.load_script(&bundled_backend_script(
        "../../../../modules/backend/hyprland-display/src/main.luau",
    ))
    .unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(
            r#"
evals = {}
monitors = {
    { name = "DP-1", description = "Left", width = 3840, height = 2160, refreshRate = 60.0, scale = 1.0, x = 6580, y = -373, transform = 0 },
    { name = "DP-2", description = "Right", width = 3840, height = 2160, refreshRate = 60.0, scale = 1.0, x = 10420, y = -373, transform = 0 },
    { name = "eDP-2", description = "Panel", width = 2880, height = 1800, refreshRate = 120.0, scale = 1.5, x = 7108, y = 1865, transform = 0 },
}
mesh.socket_stream = function() return nil end
mesh.exec = function(program, args)
    if program == "sh" then return { success = true, stdout = "instance" } end
    if args[1] == "monitors" then
        local rows = {}
        for _, m in monitors do
            rows[#rows + 1] = string.format(
                '{"name":"%s","description":"%s","width":%d,"height":%d,"refreshRate":%f,"scale":%f,"x":%d,"y":%d,"transform":%d}',
                m.name, m.description, m.width, m.height, m.refreshRate, m.scale, m.x, m.y, m.transform)
        end
        return { success = true, stdout = "[" .. table.concat(rows, ",") .. "]" }
    end
    if args[1] == "eval" then
        table.insert(evals, args[2])
        for line in string.gmatch(args[2], "[^\n]+") do
            local name, x, y = string.match(line, 'output = "([^"]+)".-position = "(%-?%d+)x(%-?%d+)"')
            for _, m in monitors do
                if m.name == name then m.x, m.y = tonumber(x), tonumber(y) end
            end
        end
        return { success = true, stdout = "ok" }
    end
    return { success = false }
end
"#,
        )
        .exec()
        .unwrap();
    ctx.call_init().unwrap();
    let lua = ctx.ensure_lua().unwrap().clone();
    let evals = || lua.globals().get::<Table>("evals").unwrap();
    let run = |ctx: &mut BackendScriptContext, name: &str, payload: serde_json::Value| {
        match ctx.run_command_with_result(name, &payload).unwrap() {
            BackendCommandRun::Finished(outcome) => outcome.result,
            BackendCommandRun::Suspended { task, .. } => panic!("{name} suspended as task {task}"),
        }
    };

    // The scaled panel's logical box is its pixel size over its scale.
    let swapped = run(
        &mut ctx,
        "set_layout",
        serde_json::json!({ "positions": [
            { "name": "DP-1", "x": 10420, "y": -373 },
            { "name": "DP-2", "x": 6580, "y": -373 },
        ] }),
    );
    assert_eq!(swapped["ok"], true, "{swapped}");
    assert_eq!(evals().raw_len(), 1, "a layout is one compositor eval");
    let code = evals().get::<String>(1).unwrap();
    let lines: Vec<&str> = code.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].contains(r#"output = "DP-1""#) && lines[0].contains(r#"position = "10420x-373""#), "{code}");
    assert!(lines[1].contains(r#"output = "DP-2""#) && lines[1].contains(r#"position = "6580x-373""#), "{code}");
    assert!(lines[0].contains(r#"mode = "3840x2160@60""#) && lines[0].contains("scale = 1"), "{code}");

    // 2880x1800 at 1.5 is 1920x1200 logical: overlapping DP-1's lower edge is refused.
    let overlap = run(
        &mut ctx,
        "set_position",
        serde_json::json!({ "name": "eDP-2", "x": 10000, "y": 1000 }),
    );
    assert_eq!(overlap["ok"], false);
    assert_eq!(evals().raw_len(), 1, "a refused layout reaches no compositor");

    // Touching edges are not an overlap: the 1920x1200 panel sits right under DP-2's bottom (y 1787).
    let below = run(
        &mut ctx,
        "set_position",
        serde_json::json!({ "name": "eDP-2", "x": 6580, "y": 1787 }),
    );
    assert_eq!(below["ok"], true, "{below}");
    let code = evals().get::<String>(2).unwrap();
    assert!(code.contains(r#"output = "eDP-2""#) && code.contains(r#"position = "6580x1787""#), "{code}");
    assert!(code.contains("scale = 1.5") && code.contains(r#"mode = "2880x1800@120""#), "{code}");

    let unknown = run(&mut ctx, "set_position", serde_json::json!({ "name": "HDMI-9", "x": 0, "y": 0 }));
    assert_eq!(unknown["ok"], false);
    let unsafe_name = run(&mut ctx, "set_position", serde_json::json!({ "name": "DP-1\"; os.exit()", "x": 0, "y": 0 }));
    assert_eq!(unsafe_name["ok"], false);
    assert_eq!(evals().raw_len(), 2);
    drop(ctx);
    let _ = std::fs::remove_dir_all(root);
}

const DISPLAY_TRANSFORM_STUB: &str = r#"
evals = {}
session = "instance"
monitors = {
    { name = "DP-1", description = "Left", width = 3840, height = 2160, refreshRate = 60.0, scale = 1.0, x = 6580, y = -373, transform = 0 },
    { name = "DP-2", description = "Right", width = 3840, height = 2160, refreshRate = 60.0, scale = 1.0, x = 10420, y = -373, transform = 0 },
    { name = "eDP-2", description = "Panel", width = 2880, height = 1800, refreshRate = 120.0, scale = 1.0, x = 7108, y = 1865, transform = 0 },
}
mesh.socket_stream = function() return nil end
mesh.exec = function(program, args)
    if program == "sh" then return { success = true, stdout = session } end
    if args[1] == "monitors" then
        local rows = {}
        for _, m in monitors do
            rows[#rows + 1] = string.format(
                '{"name":"%s","description":"%s","width":%d,"height":%d,"refreshRate":%f,"scale":%f,"x":%d,"y":%d,"transform":%d}',
                m.name, m.description, m.width, m.height, m.refreshRate, m.scale, m.x, m.y, m.transform)
        end
        return { success = true, stdout = "[" .. table.concat(rows, ",") .. "]" }
    end
    if args[1] == "eval" then
        table.insert(evals, args[2])
        for line in string.gmatch(args[2], "[^\n]+") do
            local name, x, y, t = string.match(line, 'output = "([^"]+)".-position = "(%-?%d+)x(%-?%d+)".-transform = (%d)')
            for _, m in monitors do
                if m.name == name then m.x, m.y, m.transform = tonumber(x), tonumber(y), tonumber(t) end
            end
        end
        return { success = true, stdout = "ok" }
    end
    return { success = false }
end
"#;

#[test]
fn bundled_hyprland_display_rotates_in_one_eval_without_overlap_and_persists() {
    let root = temp_storage_root("hyprland display transform");
    let script = bundled_backend_script("../../../../modules/backend/hyprland-display/src/main.luau");
    let mut ctx = BackendScriptContext::new_with_storage_root("@mesh/hyprland-display", &root);
    ctx.load_script(&script).unwrap();
    ctx.ensure_lua().unwrap().load(DISPLAY_TRANSFORM_STUB).exec().unwrap();
    let initial = ctx.call_init().unwrap();
    assert_eq!(initial.unwrap()["outputs"][0]["transform"], 0);
    let lua = ctx.ensure_lua().unwrap().clone();
    let evals = || lua.globals().get::<Table>("evals").unwrap();
    let run = |ctx: &mut BackendScriptContext, name: &str, payload: serde_json::Value| {
        match ctx.run_command_with_result(name, &payload).unwrap() {
            BackendCommandRun::Finished(outcome) => outcome.result,
            BackendCommandRun::Suspended { task, .. } => panic!("{name} suspended as task {task}"),
        }
    };

    // The right-hand panel turns portrait: its top-left stays, nothing else moves.
    let right = run(&mut ctx, "set_transform", serde_json::json!({ "name": "DP-2", "transform": 1 }));
    assert_eq!(right["ok"], true, "{right}");
    assert_eq!(evals().raw_len(), 1);
    let code = evals().get::<String>(1).unwrap();
    assert_eq!(code.lines().count(), 1, "{code}");
    assert!(
        code.contains(r#"output = "DP-2""#) && code.contains("transform = 1") && code.contains(r#"position = "10420x-373""#),
        "{code}"
    );
    assert!(code.contains(r#"mode = "3840x2160@60""#) && code.contains("scale = 1"), "{code}");

    // Another rule for the turned output restates its transform.
    let scaled = run(&mut ctx, "set_scale", serde_json::json!({ "name": "DP-2", "scale": 2.0 }));
    assert_eq!(scaled["ok"], true, "{scaled}");
    assert!(evals().get::<String>(2).unwrap().contains("transform = 1"));

    // Turning the left panel makes its box 2160x3840, which covers the laptop
    // panel: the laptop moves down in the same eval, DP-2 stays.
    let left = run(&mut ctx, "set_transform", serde_json::json!({ "name": "DP-1", "transform": 3 }));
    assert_eq!(left["ok"], true, "{left}");
    assert_eq!(evals().raw_len(), 3);
    let code = evals().get::<String>(3).unwrap();
    let lines: Vec<&str> = code.lines().collect();
    assert_eq!(lines.len(), 2, "{code}");
    assert!(lines[0].contains(r#"output = "DP-1""#) && lines[0].contains("transform = 3"), "{code}");
    assert!(lines[1].contains(r#"output = "eDP-2""#) && lines[1].contains(r#"position = "7108x3467""#) && lines[1].contains("transform = 0"), "{code}");
    // A batched layout can rotate and reposition together; overlaps are refused.
    let back = run(
        &mut ctx,
        "set_layout",
        serde_json::json!({ "positions": [{ "name": "DP-1", "transform": 0 }] }),
    );
    assert_eq!(back["ok"], true, "{back}");
    assert_eq!(evals().raw_len(), 4);
    let batched = run(
        &mut ctx,
        "set_layout",
        serde_json::json!({ "positions": [
            { "name": "DP-1", "x": 0, "y": 0, "transform": 1 },
            { "name": "eDP-2", "x": 2160, "y": 0 },
        ] }),
    );
    assert_eq!(batched["ok"], true, "{batched}");
    assert_eq!(evals().raw_len(), 5, "rotate and move are one eval");
    let overlap = run(
        &mut ctx,
        "set_layout",
        serde_json::json!({ "positions": [{ "name": "eDP-2", "x": 0, "y": 0, "transform": 0 }] }),
    );
    assert_eq!(overlap["ok"], false);
    for bad in [
        serde_json::json!({ "name": "DP-9", "transform": 1 }),
        serde_json::json!({ "name": "DP-1", "transform": 8 }),
        serde_json::json!({ "name": "DP-1", "transform": -1 }),
        serde_json::json!({ "name": "DP-1", "transform": 1.5 }),
    ] {
        assert_eq!(run(&mut ctx, "set_transform", bad)["ok"], false);
    }
    assert_eq!(evals().raw_len(), 5, "refused changes reach no compositor");
    drop(ctx);

    // A new Hyprland session restores the saved orientation with the saved layout.
    let mut next = BackendScriptContext::new_with_storage_root("@mesh/hyprland-display", &root);
    next.load_script(&script).unwrap();
    next.ensure_lua().unwrap().load(DISPLAY_TRANSFORM_STUB).exec().unwrap();
    next.ensure_lua().unwrap().load(r#"session = "second""#).exec().unwrap();
    next.call_init().unwrap();
    let lua = next.ensure_lua().unwrap().clone();
    let restored = lua.globals().get::<Table>("evals").unwrap().get::<String>(1).unwrap();
    assert!(restored.contains(r#"output = "DP-1""#) && restored.contains(r#"position = "0x0""#) && restored.contains("transform = 1"), "{restored}");
    assert!(restored.contains(r#"output = "DP-2""#) && restored.contains("transform = 1"), "{restored}");
    drop(next);
    let _ = std::fs::remove_dir_all(root);
}

const DISPLAY_PROFILE_STUB: &str = r#"
evals = {}
session = "instance"
vrr = 0
monitors = {
    { name = "DP-1", description = "HP Inc. HP E32k G5", width = 3840, height = 2160, refreshRate = 60.0, scale = 1.0, x = 6580, y = -373, transform = 0, connected = true, disabled = false },
    { name = "DP-2", description = "HP Inc. HP U32 4K HDR", width = 3840, height = 2160, refreshRate = 60.0, scale = 1.0, x = 10420, y = -373, transform = 0, connected = true, disabled = false },
    { name = "eDP-2", description = "Samsung Display Corp.", width = 2880, height = 1800, refreshRate = 120.0, scale = 1.0, x = 7108, y = 1865, transform = 0, connected = true, disabled = false },
}
mesh.socket_stream = function() return nil end
mesh.exec = function(program, args)
    if program == "sh" then return { success = true, stdout = session } end
    if args[1] == "monitors" then
        local include_disabled = args[2] == "all"
        local rows = {}
        for _, m in monitors do
            if m.connected and (include_disabled or not m.disabled) then
                rows[#rows + 1] = string.format(
                    '{"name":"%s","description":"%s","width":%d,"height":%d,"refreshRate":%f,"scale":%f,"x":%d,"y":%d,"transform":%d,"vrr":%s,"disabled":%s}',
                    m.name, m.description, m.width, m.height, m.refreshRate, m.scale, m.x, m.y, m.transform,
                    (not m.disabled and vrr == 1) and "true" or "false",
                    m.disabled and "true" or "false")
            end
        end
        return { success = true, stdout = "[" .. table.concat(rows, ",") .. "]" }
    end
    if args[1] == "eval" then
        table.insert(evals, args[2])
        for line in string.gmatch(args[2], "[^\n]+") do
            local disabled_name = string.match(line, 'output = "([^"]+)", disabled = true')
            if disabled_name then
                for _, m in monitors do
                    if m.name == disabled_name then m.disabled = true end
                end
            else
                local name, mode, x, y, scale, t = string.match(line, 'output = "([^"]+)", mode = "([^"]+)", position = "(%-?%d+)x(%-?%d+)", scale = ([%d%.]+), transform = (%d)')
                for _, m in monitors do
                    if m.name == name then
                        local w, h = string.match(mode, "^(%d+)x(%d+)")
                        m.width, m.height = tonumber(w), tonumber(h)
                        m.x, m.y, m.scale, m.transform = tonumber(x), tonumber(y), tonumber(scale), tonumber(t)
                        if line:find("disabled = false", 1, true) then m.disabled = false end
                    end
                end
            end
            local v = string.match(line, "vrr = (%d)")
            if v then vrr = tonumber(v) end
        end
        return { success = true, stdout = "ok" }
    end
    return { success = false }
end
"#;

fn display_fixture(root: &std::path::Path, setup: &str) -> BackendScriptContext {
    let script =
        bundled_backend_script("../../../../modules/backend/hyprland-display/src/main.luau");
    let mut ctx = BackendScriptContext::new_with_storage_root("@mesh/hyprland-display", root);
    ctx.load_script(&script).unwrap();
    let lua = ctx.ensure_lua().unwrap();
    lua.load(DISPLAY_PROFILE_STUB).exec().unwrap();
    lua.load(setup).exec().unwrap();
    ctx.set_has_consumers(true);
    ctx.call_init().unwrap();
    ctx
}

fn display_request(
    ctx: &mut BackendScriptContext,
    name: &str,
    data: serde_json::Value,
) -> serde_json::Value {
    let outcome = ctx.run_command_finished(name, &data).unwrap();
    assert!(outcome.error.is_none(), "{name}: {:?}", outcome.error);
    outcome.result
}

#[test]
fn bundled_hyprland_display_distinguishes_unnamed_and_identical_monitors() {
    use serde_json::json;
    let root = temp_storage_root("display identity");
    let mut ctx = display_fixture(
        &root,
        r#"monitors[1].description, monitors[2].description = "", """#,
    );
    for (name, primary) in [("Default", ""), ("Explicit", "DP-1")] {
        assert_eq!(
            display_request(
                &mut ctx,
                "save_profile",
                json!({"name": name, "primary": primary})
            )["ok"],
            true
        );
    }
    let profiles = ctx.run_poll().unwrap().unwrap()["profiles"].clone();
    assert_eq!(profiles[0]["primary"], "");
    assert_eq!(profiles[1]["primary"], "DP-1");
    let lua = ctx.ensure_lua().unwrap().clone();
    lua.load(r#"monitors[1].name = "DP-3""#).exec().unwrap();
    let profiles = ctx.run_poll().unwrap().unwrap()["profiles"].clone();
    assert_eq!(profiles[1]["matches_connected"], false);
    assert_eq!(profiles[1]["primary"], "");
    lua.load(r#"monitors[1].description, monitors[2].description = "Identical", "Identical""#)
        .exec()
        .unwrap();
    ctx.run_poll().unwrap();
    assert_eq!(
        display_request(
            &mut ctx,
            "save_profile",
            json!({"name":"Pair", "primary":"DP-3"})
        )["ok"],
        true
    );
    lua.load("monitors[1], monitors[2] = monitors[2], monitors[1]")
        .exec()
        .unwrap();
    let profiles = ctx.run_poll().unwrap().unwrap()["profiles"].clone();
    assert_eq!(profiles[2]["primary"], "DP-3");
    lua.load(r#"monitors[2].name = "DP-4""#).exec().unwrap();
    assert_eq!(
        ctx.run_poll().unwrap().unwrap()["profiles"][2]["primary"],
        "DP-4"
    );
    lua.load(r#"monitors[1].name = "DP-5""#).exec().unwrap();
    let profiles = ctx.run_poll().unwrap().unwrap()["profiles"].clone();
    assert_eq!(profiles[2]["matches_connected"], false);
    assert_eq!(profiles[2]["primary"], "");
}

#[test]
fn bundled_hyprland_display_preview_expires_after_settings_closes() {
    use serde_json::json;
    let root = temp_storage_root("display preview timeout");
    let mut ctx = display_fixture(&root, "");
    assert_eq!(
        display_request(
            &mut ctx,
            "save_profile",
            json!({"name":"Dock", "primary":"DP-1"})
        )["ok"],
        true
    );
    assert_eq!(
        display_request(&mut ctx, "set_scale", json!({"name":"eDP-2", "scale":1.5}))["ok"],
        true
    );
    assert_eq!(
        display_request(
            &mut ctx,
            "preview_change",
            json!({"change":{"kind":"profile","name":"Dock"}})
        )["ok"],
        true
    );
    let shown = ctx.run_poll().unwrap().unwrap();
    assert_eq!(shown["outputs"][2]["scale"], 1.0);
    assert_eq!(shown["preview"]["status"], "pending");
    assert_eq!(shown["preview"]["primary"], "DP-1");
    assert_eq!(
        display_request(&mut ctx, "set_scale", json!({"name":"eDP-2", "scale":2}))["ok"],
        false
    );
    ctx.set_has_consumers(false);
    let before = std::time::Instant::now();
    ctx.run_due_tasks(before + std::time::Duration::from_secs(14));
    assert_eq!(ctx.pending_task_count(), 1);
    let expired = ctx.run_due_tasks(before + std::time::Duration::from_secs(16));
    assert!(expired.errors.is_empty(), "{:?}", expired.errors);
    let state = expired.state.unwrap();
    assert_eq!(state["outputs"][2]["scale"], 1.5);
    assert_eq!(state["preview"]["status"], "expired");
    assert_eq!(
        display_request(
            &mut ctx,
            "finish_preview",
            json!({"id":shown["preview"]["id"],"keep":true})
        )["ok"],
        false
    );
    drop(ctx);
    let mut next = display_fixture(&root, r#"session = "new session""#);
    assert_eq!(
        next.run_poll().unwrap().unwrap()["outputs"][2]["scale"],
        1.5
    );
}

#[test]
fn bundled_hyprland_display_preview_supersedes_stale_confirmation_and_keeps_only_on_request() {
    use serde_json::json;
    let root = temp_storage_root("display preview lifecycle");
    let mut ctx = display_fixture(&root, "");
    let change = |ctx: &mut BackendScriptContext, t| {
        assert_eq!(
            display_request(
                ctx,
                "preview_change",
                json!({"change":{"kind":"transform","name":"DP-1","transform":t}})
            )["ok"],
            true
        );
        let state = ctx.run_poll().unwrap().unwrap();
        assert_eq!(state["outputs"][0]["transform"], t);
        state["preview"]["id"].clone()
    };
    let first = change(&mut ctx, 1);
    let second = change(&mut ctx, 2);
    assert_ne!(first, second);
    assert_eq!(ctx.pending_task_count(), 1);
    assert_eq!(
        display_request(&mut ctx, "finish_preview", json!({"id":first,"keep":true}))["ok"],
        false
    );
    assert_eq!(
        display_request(
            &mut ctx,
            "finish_preview",
            json!({"id":second,"keep":false})
        )["ok"],
        true
    );
    assert_eq!(
        ctx.run_poll().unwrap().unwrap()["outputs"][0]["transform"],
        0
    );
    let third = change(&mut ctx, 2);
    assert_eq!(
        display_request(&mut ctx, "finish_preview", json!({"id":third,"keep":true}))["ok"],
        true
    );
    assert_eq!(ctx.pending_task_count(), 0);
    drop(ctx);
    let mut next = display_fixture(&root, r#"session = "new session""#);
    assert_eq!(
        next.run_poll().unwrap().unwrap()["outputs"][0]["transform"],
        2
    );
}

#[test]
fn bundled_hyprland_display_startup_verifies_only_changed_rules_after_a_plugin_reload() {
    use serde_json::json;
    let root = temp_storage_root("display config reload");
    let mut ctx = display_fixture(&root, "");
    assert_eq!(
        display_request(&mut ctx, "set_scale", json!({"name":"eDP-2", "scale":1.5}))["ok"],
        true
    );
    drop(ctx);
    let mut next = display_fixture(&root, r#"session = "second""#);
    let lua = next.ensure_lua().unwrap().clone();
    assert_eq!(lua.globals().get::<Table>("evals").unwrap().raw_len(), 1);
    lua.load("monitors[3].scale = 1.0").exec().unwrap();
    next.set_has_consumers(false);
    let run = next.run_due_tasks(std::time::Instant::now() + std::time::Duration::from_secs(2));
    assert!(run.errors.is_empty(), "{:?}", run.errors);
    assert_eq!(lua.globals().get::<Table>("evals").unwrap().raw_len(), 2);
    assert_eq!(run.state.unwrap()["outputs"][2]["scale"], 1.5);
    assert_eq!(next.pending_task_count(), 0);
    drop(next);
    let mut clean = display_fixture(&root, r#"session = "third""#);
    let lua = clean.ensure_lua().unwrap().clone();
    let run = clean.run_due_tasks(std::time::Instant::now() + std::time::Duration::from_secs(2));
    assert!(run.errors.is_empty());
    assert_eq!(lua.globals().get::<Table>("evals").unwrap().raw_len(), 1);
    assert_eq!(clean.pending_task_count(), 0);
}

#[test]
fn bundled_hyprland_display_restore_keeps_saved_anchors_and_skips_an_unchanged_layout() {
    use serde_json::json;
    let root = temp_storage_root("display anchor restore");
    let mut ctx = display_fixture(&root, "monitors[3].scale = 1.5");
    assert_eq!(
        display_request(
            &mut ctx,
            "save_profile",
            json!({"name":"Desk","primary":"DP-1"})
        )["ok"],
        true
    );
    assert_eq!(
        display_request(&mut ctx, "apply_profile", json!({"name":"Desk"}))["ok"],
        true
    );
    drop(ctx);
    let mut next = display_fixture(&root, r#"session = "second""#);
    let rules = next
        .ensure_lua()
        .unwrap()
        .globals()
        .get::<Table>("evals")
        .unwrap()
        .get::<String>(1)
        .unwrap();
    assert!(
        rules.contains(r#"output = "DP-1""#) && rules.contains(r#"position = "6580x-373""#),
        "{rules}"
    );
    assert!(
        rules.contains(r#"output = "eDP-2""#) && rules.contains("scale = 1.5"),
        "{rules}"
    );
    drop(next);
    let mut same = display_fixture(&root, r#"session = "third"; monitors[3].scale = 1.5"#);
    assert_eq!(
        same.ensure_lua()
            .unwrap()
            .globals()
            .get::<Table>("evals")
            .unwrap()
            .raw_len(),
        0
    );
    assert_eq!(same.pending_task_count(), 0);
}

#[test]
fn bundled_hyprland_display_preview_recovers_unconfirmed_output_after_provider_restart() {
    use serde_json::json;
    let root = temp_storage_root("display preview restart");
    let mut ctx = display_fixture(&root, "");
    assert_eq!(
        display_request(
            &mut ctx,
            "preview_change",
            json!({"change":{"kind":"enabled","name":"DP-2","enabled":false}})
        )["ok"],
        true
    );
    assert_eq!(
        ctx.run_poll().unwrap().unwrap()["outputs"][1]["disabled"],
        true
    );
    drop(ctx);
    let mut next = display_fixture(&root, "monitors[2].disabled = true");
    assert_eq!(
        next.run_poll().unwrap().unwrap()["outputs"][1]["disabled"],
        false
    );
    drop(next);
    let mut again = display_fixture(&root, "monitors[2].disabled = true");
    assert_eq!(
        again.run_poll().unwrap().unwrap()["outputs"][1]["disabled"],
        true
    );
}

#[test]
fn bundled_hyprland_display_saves_and_applies_profiles_in_one_eval() {
    let root = temp_storage_root("hyprland display profiles");
    let script = bundled_backend_script("../../../../modules/backend/hyprland-display/src/main.luau");
    let mut ctx = BackendScriptContext::new_with_storage_root("@mesh/hyprland-display", &root);
    ctx.load_script(&script).unwrap();
    ctx.ensure_lua().unwrap().load(DISPLAY_PROFILE_STUB).exec().unwrap();
    ctx.set_has_consumers(true);
    let initial = ctx.call_init().unwrap().unwrap();
    assert!(initial["profiles"].as_array().is_none_or(Vec::is_empty) && initial["profiles"].as_object().is_none_or(|o| o.is_empty()), "{initial:?}");
    let lua = ctx.ensure_lua().unwrap().clone();
    let evals = || lua.globals().get::<Table>("evals").unwrap();
    let run = |ctx: &mut BackendScriptContext, name: &str, payload: serde_json::Value| {
        match ctx.run_command_with_result(name, &payload).unwrap() {
            BackendCommandRun::Finished(outcome) => outcome,
            BackendCommandRun::Suspended { task, .. } => panic!("{name} suspended as task {task}"),
        }
    };
    let result = |ctx: &mut BackendScriptContext, name: &str, payload: serde_json::Value| {
        run(ctx, name, payload).result
    };

    let saved = result(&mut ctx, "save_profile", serde_json::json!({ "name": "  Desk  ", "primary": "DP-1" }));
    assert_eq!(saved["ok"], true, "{saved}");
    assert_eq!(evals().raw_len(), 0, "saving touches no compositor");
    let state = ctx.run_poll().unwrap().unwrap();
    assert_eq!(state["active_profile"], "Desk", "{state:?}");
    let profile = &state["profiles"][0];
    assert_eq!(profile["name"], "Desk");
    assert_eq!(profile["matches_connected"], true);
    assert_eq!(profile["primary"], "DP-1");
    assert_eq!(profile["outputs"].as_array().map(Vec::len), Some(3));
    assert_eq!(profile["outputs"][2]["mode"], "2880x1800@120");

    // Rotating one monitor and scaling the laptop panel leaves the Desk profile.
    assert_eq!(result(&mut ctx, "set_scale", serde_json::json!({ "name": "eDP-2", "scale": 1.5 }))["ok"], true);
    assert_eq!(result(&mut ctx, "set_transform", serde_json::json!({ "name": "DP-2", "transform": 1 }))["ok"], true);
    assert_eq!(evals().raw_len(), 2);
    let state = ctx.run_poll().unwrap().unwrap();
    assert_eq!(state["active_profile"], "", "{state:?}");
    assert_eq!(result(&mut ctx, "set_adaptive_sync", serde_json::json!({ "enabled": true }))["ok"], true);
    assert_eq!(result(&mut ctx, "save_profile", serde_json::json!({ "name": "Presentation", "primary": "eDP-2" }))["ok"], true);
    assert_eq!(result(&mut ctx, "set_profile_auto", serde_json::json!({ "name": "Presentation", "enabled": true }))["ok"], true);
    assert_eq!(evals().raw_len(), 3);

    // Applying Desk undoes the scale, rotation and adaptive sync in ONE eval.
    let applied = result(&mut ctx, "apply_profile", serde_json::json!({ "name": "Desk" }));
    assert_eq!(applied["ok"], true, "{applied}");
    assert_eq!(evals().raw_len(), 4, "one eval for the whole profile");
    let code = evals().get::<String>(4).unwrap();
    let lines: Vec<&str> = code.lines().collect();
    assert_eq!(lines.len(), 3, "{code}");
    assert!(lines[0].contains(r#"output = "DP-2""#) && lines[0].contains("transform = 0"), "{code}");
    assert!(lines[1].contains(r#"output = "eDP-2""#) && lines[1].contains("scale = 1,") && lines[1].contains(r#"mode = "2880x1800@120""#), "{code}");
    assert!(lines[2].contains("vrr = 0"), "{code}");
    let state = ctx.run_poll().unwrap().unwrap();
    assert_eq!(state["active_profile"], "Desk", "{state:?}");

    // Applying the profile that is already in effect sends nothing.
    assert_eq!(result(&mut ctx, "apply_profile", serde_json::json!({ "name": "Desk" }))["ok"], true);
    assert_eq!(evals().raw_len(), 4);
    assert_eq!(result(&mut ctx, "apply_profile", serde_json::json!({ "name": "Nope" }))["ok"], false);

    // Rename, collision and delete.
    assert_eq!(result(&mut ctx, "rename_profile", serde_json::json!({ "name": "Desk", "new_name": "Presentation" }))["ok"], false);
    assert_eq!(result(&mut ctx, "rename_profile", serde_json::json!({ "name": "Desk", "new_name": "Desk - 3 monitors" }))["ok"], true);
    assert_eq!(result(&mut ctx, "save_profile", serde_json::json!({ "name": "" , "primary": "" }))["ok"], false);
    let state = ctx.run_poll().unwrap().unwrap();
    assert_eq!(state["active_profile"], "Desk - 3 monitors");

    // Unplugging the laptop panel: the 3-monitor profile no longer matches the
    // set, but still applies to the two monitors that are connected.
    lua.load(r#"monitors[3].connected = false"#).exec().unwrap();
    lua.load(r#"monitors[1].x = 0; monitors[2].x = 3840; monitors[2].transform = 1"#).exec().unwrap();
    let before = evals().raw_len();
    let state = ctx.run_poll().unwrap().unwrap();
    assert_eq!(state["outputs"].as_array().map(Vec::len), Some(2));
    assert_eq!(evals().raw_len(), before, "no automatic profile for this set");
    assert_eq!(state["profiles"][0]["matches_connected"], false);
    assert_eq!(state["active_profile"], "");
    let partial = result(&mut ctx, "apply_profile", serde_json::json!({ "name": "Desk - 3 monitors" }));
    assert_eq!(partial["ok"], true, "{partial}");
    let code = evals().get::<String>(before + 1).unwrap();
    assert!(code.contains(r#"position = "6580x-373""#) && code.contains(r#"position = "10420x-373""#), "{code}");
    assert!(!code.contains("eDP-2"), "a disconnected output is ignored: {code}");

    // Hotplug: the automatic profile is applied once its monitors are all there.
    lua.load(r#"monitors[3].connected = true; monitors[3].scale = 1.5"#).exec().unwrap();
    let before = evals().raw_len();
    let state = ctx.run_poll().unwrap().unwrap();
    assert_eq!(evals().raw_len(), before + 1, "the automatic profile applied on hotplug");
    let code = evals().get::<String>(before + 1).unwrap();
    assert!(code.contains(r#"output = "DP-2""#) && code.contains("transform = 1") && code.contains("vrr = 1"), "{code}");
    assert_eq!(state["active_profile"], "Presentation", "{state:?}");
    // An unchanged set triggers nothing more.
    let before = evals().raw_len();
    ctx.run_poll().unwrap();
    assert_eq!(evals().raw_len(), before);

    // Delete and persistence across a restart.
    assert_eq!(result(&mut ctx, "delete_profile", serde_json::json!({ "name": "Desk - 3 monitors" }))["ok"], true);
    assert_eq!(result(&mut ctx, "delete_profile", serde_json::json!({ "name": "Desk - 3 monitors" }))["ok"], false);
    drop(ctx);
    let mut next = BackendScriptContext::new_with_storage_root("@mesh/hyprland-display", &root);
    next.load_script(&script).unwrap();
    next.ensure_lua().unwrap().load(DISPLAY_PROFILE_STUB).exec().unwrap();
    next.set_has_consumers(true);
    let restored = next.call_init().unwrap().unwrap();
    let names: Vec<&str> = restored["profiles"].as_array().unwrap().iter().filter_map(|p| p["name"].as_str()).collect();
    assert_eq!(names, vec!["Presentation"]);
    assert_eq!(restored["profiles"][0]["auto"], true);
    drop(next);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn bundled_hyprland_display_profiles_refuse_overlap_and_unknown_shapes() {
    let root = temp_storage_root("hyprland display profile refusal");
    let script = bundled_backend_script("../../../../modules/backend/hyprland-display/src/main.luau");
    let mut ctx = BackendScriptContext::new_with_storage_root("@mesh/hyprland-display", &root);
    ctx.load_script(&script).unwrap();
    ctx.ensure_lua().unwrap().load(DISPLAY_PROFILE_STUB).exec().unwrap();
    ctx.call_init().unwrap();
    let lua = ctx.ensure_lua().unwrap().clone();
    let evals = || lua.globals().get::<Table>("evals").unwrap();
    let mut run = |name: &str, payload: serde_json::Value| match ctx.run_command_with_result(name, &payload).unwrap() {
        BackendCommandRun::Finished(outcome) => outcome.result,
        BackendCommandRun::Suspended { task, .. } => panic!("{name} suspended as task {task}"),
    };
    let entry = |name: &str, description: &str, x: i64, y: i64, mode: &str| serde_json::json!({
        "name": name, "description": description, "mode": mode, "x": x, "y": y, "scale": 1.0, "transform": 0, "hdr": false,
    });
    // Both monitors at the origin would overlap.
    let overlap = run("apply_config", serde_json::json!({ "adaptive_sync": false, "outputs": [
        entry("DP-1", "HP Inc. HP E32k G5", 0, 0, "3840x2160@60"),
        entry("DP-2", "HP Inc. HP U32 4K HDR", 100, 0, "3840x2160@60"),
    ] }));
    assert_eq!(overlap["ok"], false, "{overlap}");
    let bad_mode = run("apply_config", serde_json::json!({ "adaptive_sync": false, "outputs": [
        entry("DP-1", "HP Inc. HP E32k G5", 0, 0, "big"),
    ] }));
    assert_eq!(bad_mode["ok"], false);
    let stranger = run("apply_config", serde_json::json!({ "adaptive_sync": false, "outputs": [
        entry("DP-1", "Other Brand 24", 0, 0, "1920x1080@60"),
    ] }));
    assert_eq!(stranger["ok"], false, "a different monitor on a known connector is not matched: {stranger}");
    assert_eq!(evals().raw_len(), 0, "refused configurations reach no compositor");
    // A dock that renames the connector still matches by description.
    let moved = run("apply_config", serde_json::json!({ "adaptive_sync": false, "outputs": [
        entry("DP-7", "HP Inc. HP E32k G5", 0, 0, "3840x2160@60"),
    ] }));
    assert_eq!(moved["ok"], true, "{moved}");
    assert!(evals().get::<String>(1).unwrap().contains(r#"output = "DP-1""#));
    drop(ctx);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn bundled_hyprland_display_disables_and_reenables_outputs_in_profiles() {
    let root = temp_storage_root("hyprland display disabled outputs");
    let script = bundled_backend_script("../../../../modules/backend/hyprland-display/src/main.luau");
    let mut ctx = BackendScriptContext::new_with_storage_root("@mesh/hyprland-display", &root);
    ctx.load_script(&script).unwrap();
    ctx.ensure_lua().unwrap().load(DISPLAY_PROFILE_STUB).exec().unwrap();
    ctx.set_has_consumers(true);
    let initial = ctx.call_init().unwrap().unwrap();
    assert_eq!(initial["outputs"][2]["disabled"], false);
    let lua = ctx.ensure_lua().unwrap().clone();
    let evals = || lua.globals().get::<Table>("evals").unwrap();
    let run = |ctx: &mut BackendScriptContext, name: &str, payload: serde_json::Value| {
        match ctx.run_command_with_result(name, &payload).unwrap() {
            BackendCommandRun::Finished(outcome) => outcome.result,
            BackendCommandRun::Suspended { task, .. } => panic!("{name} suspended as task {task}"),
        }
    };

    // Save the 3-monitor enabled arrangement first.
    assert_eq!(run(&mut ctx, "save_profile", serde_json::json!({ "name": "All three", "primary": "DP-1" }))["ok"], true);

    // Disable the laptop panel and save a "Docked" profile.
    let disabled = run(&mut ctx, "set_enabled", serde_json::json!({ "name": "eDP-2", "enabled": false }));
    assert_eq!(disabled["ok"], true, "{disabled}");
    assert_eq!(evals().raw_len(), 1);
    assert_eq!(
        evals().get::<String>(1).unwrap(),
        r#"hl.monitor({ output = "eDP-2", disabled = true })"#
    );
    let state = ctx.run_poll().unwrap().unwrap();
    assert_eq!(state["outputs"].as_array().map(Vec::len), Some(3), "disabled outputs stay visible via monitors all");
    assert_eq!(state["outputs"][2]["disabled"], true);
    assert_eq!(state["active_profile"], "");
    // Disabled outputs do not accept scale or position edits.
    assert_eq!(run(&mut ctx, "set_scale", serde_json::json!({ "name": "eDP-2", "scale": 1.5 }))["ok"], false);
    assert_eq!(run(&mut ctx, "set_position", serde_json::json!({ "name": "eDP-2", "x": 0, "y": 0 }))["ok"], false);
    // Moving DP-1 into disabled eDP-2's stale coordinates is allowed (disabled outputs skip overlap checks).
    assert_eq!(run(&mut ctx, "set_position", serde_json::json!({ "name": "DP-1", "x": 6580, "y": 1000 }))["ok"], true);
    assert_eq!(run(&mut ctx, "set_position", serde_json::json!({ "name": "DP-1", "x": 6580, "y": -373 }))["ok"], true);

    assert_eq!(run(&mut ctx, "save_profile", serde_json::json!({ "name": "Docked", "primary": "DP-1" }))["ok"], true);
    let state = ctx.run_poll().unwrap().unwrap();
    assert_eq!(state["active_profile"], "Docked", "{state:?}");
    assert_eq!(state["profiles"][1]["outputs"][2]["disabled"], true);

    // Re-enable eDP-2 via set_enabled, then apply Docked and All three profiles.
    let before = evals().raw_len();
    let enabled = run(&mut ctx, "set_enabled", serde_json::json!({ "name": "eDP-2", "enabled": true }));
    assert_eq!(enabled["ok"], true, "{enabled}");
    assert_eq!(evals().raw_len(), before + 1);
    assert!(evals().get::<String>(before + 1).unwrap().contains(r#"output = "eDP-2", mode = "2880x1800@120""#));
    let state = ctx.run_poll().unwrap().unwrap();
    assert_eq!(state["outputs"][2]["disabled"], false);
    assert_eq!(state["active_profile"], "All three");

    // Applying Docked disables eDP-2; applying again sends nothing.
    let before = evals().raw_len();
    assert_eq!(run(&mut ctx, "apply_profile", serde_json::json!({ "name": "Docked" }))["ok"], true);
    assert_eq!(evals().raw_len(), before + 1);
    assert_eq!(
        evals().get::<String>(before + 1).unwrap(),
        r#"hl.monitor({ output = "eDP-2", disabled = true })"#
    );
    let state = ctx.run_poll().unwrap().unwrap();
    assert_eq!(state["active_profile"], "Docked");
    assert_eq!(state["outputs"][2]["disabled"], true);
    assert_eq!(run(&mut ctx, "apply_profile", serde_json::json!({ "name": "Docked" }))["ok"], true);
    assert_eq!(evals().raw_len(), before + 1, "already matching profile sends no eval");

    // Applying All three re-enables eDP-2 in one eval.
    assert_eq!(run(&mut ctx, "apply_profile", serde_json::json!({ "name": "All three" }))["ok"], true);
    assert_eq!(evals().raw_len(), before + 2);
    assert!(evals().get::<String>(before + 2).unwrap().contains(r#"output = "eDP-2", mode = "2880x1800@120""#));
    let state = ctx.run_poll().unwrap().unwrap();
    assert_eq!(state["active_profile"], "All three");
    assert_eq!(state["outputs"][2]["disabled"], false);

    // Swapping the sole active screen in one apply_config emits enable before disable.
    assert_eq!(run(&mut ctx, "set_enabled", serde_json::json!({ "name": "DP-2", "enabled": false }))["ok"], true);
    assert_eq!(run(&mut ctx, "set_enabled", serde_json::json!({ "name": "eDP-2", "enabled": false }))["ok"], true);
    let before = evals().raw_len();
    let swapped = run(&mut ctx, "apply_config", serde_json::json!({
        "adaptive_sync": false,
        "outputs": [
            { "name": "DP-1", "description": "HP Inc. HP E32k G5", "mode": "3840x2160@60", "x": 0, "y": 0, "scale": 1.0, "transform": 0, "hdr": false, "disabled": true },
            { "name": "eDP-2", "description": "Samsung Display Corp.", "mode": "2880x1800@120", "x": 0, "y": 0, "scale": 1.0, "transform": 0, "hdr": false, "disabled": false },
        ]
    }));
    assert_eq!(swapped["ok"], true, "{swapped}");
    let code = evals().get::<String>(before + 1).unwrap();
    let lines: Vec<&str> = code.lines().collect();
    assert_eq!(lines.len(), 2, "{code}");
    assert!(lines[0].contains(r#"output = "eDP-2", mode = "2880x1800@120""#), "enable must precede disable: {code}");
    assert_eq!(lines[1], r#"hl.monitor({ output = "DP-1", disabled = true })"#);
    drop(ctx);

    // A new Hyprland session restores the disabled state when another monitor is connected,
    // but refuses to disable the sole connected monitor.
    let mut next = BackendScriptContext::new_with_storage_root("@mesh/hyprland-display", &root);
    next.load_script(&script).unwrap();
    next.ensure_lua().unwrap().load(DISPLAY_PROFILE_STUB).exec().unwrap();
    next.ensure_lua().unwrap().load(r#"session = "second""#).exec().unwrap();
    next.call_init().unwrap();
    let restored = next.ensure_lua().unwrap().globals().get::<Table>("evals").unwrap().get::<String>(1).unwrap();
    assert!(restored.contains(r#"output = "DP-1", disabled = true"#), "{restored}");
    assert!(restored.contains(r#"output = "DP-2", disabled = true"#), "{restored}");
    assert!(!restored.contains(r#"output = "eDP-2", disabled = true"#), "{restored}");
    drop(next);

    let mut solo = BackendScriptContext::new_with_storage_root("@mesh/hyprland-display", &root);
    solo.load_script(&script).unwrap();
    solo.ensure_lua().unwrap().load(DISPLAY_PROFILE_STUB).exec().unwrap();
    solo.ensure_lua().unwrap().load(r#"session = "third"; monitors[2].connected = false; monitors[3].connected = false"#).exec().unwrap();
    solo.call_init().unwrap();
    let solo_evals = solo.ensure_lua().unwrap().globals().get::<Table>("evals").unwrap();
    assert_eq!(solo_evals.raw_len(), 0, "restore never disables the only connected monitor");
    drop(solo);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn bundled_hyprland_display_refuses_to_disable_every_output() {
    let root = temp_storage_root("hyprland display refuse disable all");
    let script = bundled_backend_script("../../../../modules/backend/hyprland-display/src/main.luau");
    let mut ctx = BackendScriptContext::new_with_storage_root("@mesh/hyprland-display", &root);
    ctx.load_script(&script).unwrap();
    ctx.ensure_lua().unwrap().load(DISPLAY_PROFILE_STUB).exec().unwrap();
    ctx.set_has_consumers(true);
    ctx.call_init().unwrap();
    let lua = ctx.ensure_lua().unwrap().clone();
    let evals = || lua.globals().get::<Table>("evals").unwrap();
    let run = |ctx: &mut BackendScriptContext, name: &str, payload: serde_json::Value| {
        match ctx.run_command_with_result(name, &payload).unwrap() {
            BackendCommandRun::Finished(outcome) => outcome.result,
            BackendCommandRun::Suspended { task, .. } => panic!("{name} suspended as task {task}"),
        }
    };

    // Refuses disabling all 3 at once via apply_config.
    let all_off = run(&mut ctx, "apply_config", serde_json::json!({
        "adaptive_sync": false,
        "outputs": [
            { "name": "DP-1", "description": "HP Inc. HP E32k G5", "mode": "3840x2160@60", "x": 6580, "y": -373, "scale": 1.0, "transform": 0, "hdr": false, "disabled": true },
            { "name": "DP-2", "description": "HP Inc. HP U32 4K HDR", "mode": "3840x2160@60", "x": 10420, "y": -373, "scale": 1.0, "transform": 0, "hdr": false, "disabled": true },
            { "name": "eDP-2", "description": "Samsung Display Corp.", "mode": "2880x1800@120", "x": 7108, "y": 1865, "scale": 1.0, "transform": 0, "hdr": false, "disabled": true },
        ]
    }));
    assert_eq!(all_off["ok"], false, "{all_off}");
    assert_eq!(all_off["error"], "cannot disable every output");
    assert_eq!(evals().raw_len(), 0);

    // Disable two outputs, then refuse disabling the last via both set_enabled and apply_config.
    assert_eq!(run(&mut ctx, "set_enabled", serde_json::json!({ "name": "DP-2", "enabled": false }))["ok"], true);
    assert_eq!(run(&mut ctx, "set_enabled", serde_json::json!({ "name": "eDP-2", "enabled": false }))["ok"], true);
    let before = evals().raw_len();
    let last_set = run(&mut ctx, "set_enabled", serde_json::json!({ "name": "DP-1", "enabled": false }));
    assert_eq!(last_set["ok"], false, "{last_set}");
    assert_eq!(last_set["error"], "cannot disable every output");
    let last_cfg = run(&mut ctx, "apply_config", serde_json::json!({
        "adaptive_sync": false,
        "outputs": [
            { "name": "DP-1", "description": "HP Inc. HP E32k G5", "mode": "3840x2160@60", "x": 6580, "y": -373, "scale": 1.0, "transform": 0, "hdr": false, "disabled": true },
        ]
    }));
    assert_eq!(last_cfg["ok"], false, "{last_cfg}");
    assert_eq!(last_cfg["error"], "cannot disable every output");
    assert_eq!(evals().raw_len(), before, "refused disables reach no compositor");
    drop(ctx);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn bundled_hyprland_display_auto_applies_on_passive_hotplug_without_consumers() {
    let root = temp_storage_root("hyprland display passive hotplug");
    let script = bundled_backend_script("../../../../modules/backend/hyprland-display/src/main.luau");
    let stream_stub = r#"
opens, closes = 0, 0
mesh.socket_stream = function()
    opens += 1
    return { program = "hyprland", id = source_id }
end
mesh.close_stream = function(source)
    assert(source.id == source_id)
    closes += 1
    return true
end
mesh.socket_request = function(_path, req)
    if req == "j/monitors all" then
        local r = mesh.exec("hyprctl", { "monitors", "all", "-j" })
        return { success = r.success, response = r.stdout }
    end
    return { success = false }
end
"#;

    let mut ctx = BackendScriptContext::new_with_storage_root("@mesh/hyprland-display", &root);
    ctx.load_script(&script).unwrap();
    let lua = ctx.ensure_lua().unwrap().clone();
    lua.load(DISPLAY_PROFILE_STUB).exec().unwrap();
    lua.load(stream_stub).exec().unwrap();
    let stream = ctx.stream_state().register("hyprland".into(), vec![]).unwrap();
    lua.globals().set("source_id", stream.id().raw()).unwrap();
    ctx.set_has_consumers(true);
    ctx.call_init().unwrap();
    let count = |lua: &mlua::Lua, key: &str| lua.globals().get::<u32>(key).unwrap();
    let evals = |lua: &mlua::Lua| lua.globals().get::<Table>("evals").unwrap();
    let run = |ctx: &mut BackendScriptContext, name: &str, payload: serde_json::Value| {
        match ctx.run_command_with_result(name, &payload).unwrap() {
            BackendCommandRun::Finished(outcome) => outcome.result,
            BackendCommandRun::Suspended { task, .. } => panic!("{name} suspended as task {task}"),
        }
    };
    assert_eq!(count(&lua, "opens"), 1);

    // Save an automatic profile with DP-2 rotated and eDP-2 disabled.
    assert_eq!(run(&mut ctx, "set_transform", serde_json::json!({ "name": "DP-2", "transform": 1 }))["ok"], true);
    assert_eq!(run(&mut ctx, "set_enabled", serde_json::json!({ "name": "eDP-2", "enabled": false }))["ok"], true);
    assert_eq!(run(&mut ctx, "save_profile", serde_json::json!({ "name": "Docked", "primary": "DP-1" }))["ok"], true);
    assert_eq!(run(&mut ctx, "set_profile_auto", serde_json::json!({ "name": "Docked", "enabled": true }))["ok"], true);

    // Unplug eDP-2 and reset DP-2 while consumers are still connected, then drop consumers.
    lua.load("monitors[3].connected = false; monitors[3].disabled = false; monitors[2].transform = 0").exec().unwrap();
    ctx.run_poll().unwrap();
    ctx.set_has_consumers(false);
    ctx.run_demand_hook(false).unwrap();
    assert_eq!(count(&lua, "closes"), 0, "event stream stays open while an automatic profile exists");

    // Non-hotplug events schedule no timer when no consumers are attached.
    ctx.run_stream_batch_for_stream(&stream, &["focusedmon>>DP-1,1".into()]).unwrap();
    assert_eq!(ctx.pending_task_count(), 0);

    // Plug eDP-2 back in: monitoraddedv2 schedules a debounced task.delay and auto-applies with zero run_poll calls.
    lua.load("monitors[3].connected = true; monitors[3].disabled = false").exec().unwrap();
    let before = evals(&lua).raw_len();
    ctx.run_stream_batch_for_stream(&stream, &["monitoraddedv2>>3,eDP-2,Samsung Display Corp.".into()]).unwrap();
    assert_eq!(ctx.pending_task_count(), 1);
    assert_eq!(evals(&lua).raw_len(), before, "debounced until delay elapses");
    // A burst second event resets the debounce timer without duplicating work.
    ctx.run_stream_batch_for_stream(&stream, &["monitoradded>>eDP-2".into()]).unwrap();
    assert_eq!(ctx.pending_task_count(), 1);
    let task_run = ctx.run_due_tasks(std::time::Instant::now() + std::time::Duration::from_millis(350));
    assert!(task_run.errors.is_empty(), "{:?}", task_run.errors);
    assert_eq!(ctx.pending_task_count(), 0);
    assert_eq!(evals(&lua).raw_len(), before + 1, "automatic profile applied without any run_poll");
    let applied_code = evals(&lua).get::<String>(before + 1).unwrap();
    assert!(applied_code.contains(r#"output = "DP-2""#) && applied_code.contains("transform = 1"), "{applied_code}");
    assert!(applied_code.contains(r#"output = "eDP-2", disabled = true"#), "{applied_code}");
    assert_eq!(task_run.state.unwrap()["active_profile"], "Docked");
    drop(ctx);

    // Same-session restart with has_consumers == false opens the stream and seeds known_key.
    let mut next = BackendScriptContext::new_with_storage_root("@mesh/hyprland-display", &root);
    next.load_script(&script).unwrap();
    let next_lua = next.ensure_lua().unwrap().clone();
    next_lua.load(DISPLAY_PROFILE_STUB).exec().unwrap();
    next_lua.load(stream_stub).exec().unwrap();
    next_lua.load("monitors[3].connected = false").exec().unwrap();
    let next_stream = next.stream_state().register("hyprland".into(), vec![]).unwrap();
    next_lua.globals().set("source_id", next_stream.id().raw()).unwrap();
    next.set_has_consumers(false);
    next.call_init().unwrap();
    assert_eq!(count(&next_lua, "opens"), 1, "same-session restart subscribes for auto profiles");
    assert_eq!(evals(&next_lua).raw_len(), 0);

    // Reconnecting eDP-2 immediately triggers debounced auto-apply (known_key was seeded on start).
    next_lua.load("monitors[3].connected = true; monitors[3].disabled = false").exec().unwrap();
    next.run_stream_batch_for_stream(&next_stream, &["monitoraddedv2>>3,eDP-2,Samsung Display Corp.".into()]).unwrap();
    let task_run = next.run_due_tasks(std::time::Instant::now() + std::time::Duration::from_millis(350));
    assert!(task_run.errors.is_empty(), "{:?}", task_run.errors);
    assert_eq!(evals(&next_lua).raw_len(), 1, "auto-applied after same-session restart with zero polls");
    assert_eq!(task_run.state.unwrap()["active_profile"], "Docked");

    // Turning auto off while has_consumers == false closes the event stream.
    assert_eq!(run(&mut next, "set_profile_auto", serde_json::json!({ "name": "Docked", "enabled": false }))["ok"], true);
    assert_eq!(count(&next_lua, "closes"), 1, "turning off the last auto profile closes the stream");
    drop(next);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn bundled_recorder_announces_only_successful_owned_recordings() {
    let mut ctx = BackendScriptContext::new("@mesh/wf-recorder");
    ctx.load_script(&bundled_backend_script(
        "../../../../modules/backend/wf-recorder/src/main.luau",
    ))
    .unwrap();
    let videos = temp_storage_root("recorder output");
    let lua = ctx.ensure_lua().unwrap().clone();
    let videos_for_command = videos.clone();
    let run_shell = lua
        .create_function(move |lua, command: String| {
            let output = std::process::Command::new("sh")
                .args(["-c", &command])
                .env("XDG_VIDEOS_DIR", &videos_for_command)
                .output()
                .map_err(mlua::Error::external)?;
            let result = lua.create_table()?;
            result.set("success", output.status.success())?;
            result.set("stdout", lua.create_string(&output.stdout)?)?;
            Ok(result)
        })
        .unwrap();
    lua.globals().set("run_shell", run_shell).unwrap();
    lua.load(
        r#"
launches = 0
saved = {}
os = { time = function() return 42 end }
mesh.exec = function(program, args)
    if program == "sh" then
        return run_shell(args[2])
    end
    return { success = false }
end
mesh.exec_stream = function(program, args)
    assert(program == "wf-recorder" and args[1] == "-f")
    launches += 1
    return { id = launches, program = program }
end
function deliver_exit(id, success)
    local self = { RecordingSaved = { fire = function(_, payload) table.insert(saved, payload.path) end } }
    on_stream_event(self, { type = "exited", stream = { id = id }, success = success })
end
"#,
    )
    .exec()
    .unwrap();
    ctx.call_init().unwrap();
    assert!(ctx.has_stream_event_handler());
    let lua = ctx.ensure_lua().unwrap().clone();
    let exit = lua.globals().get::<Function>("deliver_exit").unwrap();
    let saved = lua.globals().get::<Table>("saved").unwrap();

    let first = ctx
        .run_command_finished("toggle", &serde_json::json!({}))
        .unwrap()
        .state
        .unwrap();
    let saved_path = first["output"].as_str().unwrap();
    exit.call::<()>((1, true)).unwrap();
    assert_eq!(saved.get::<String>(1).unwrap(), saved_path);

    let second = ctx
        .run_command_finished("toggle", &serde_json::json!({}))
        .unwrap()
        .state
        .unwrap();
    assert_ne!(first["output"], second["output"]);
    assert_eq!(first["started_at"], second["started_at"]);
    for output in [saved_path, second["output"].as_str().unwrap()] {
        let path = std::path::Path::new(output);
        assert_eq!(path.extension().unwrap(), "mp4");
        assert!(path.parent().unwrap().is_dir());
        assert_eq!(
            path.parent().unwrap().parent().unwrap(),
            videos.join("Recordings")
        );
    }
    exit.call::<()>((1, true)).unwrap();
    let recording = ctx.take_service_state_snapshot().unwrap().unwrap();
    assert_eq!(recording["recording"], true);
    assert_eq!(recording["output"], second["output"]);
    exit.call::<()>((2, false)).unwrap();
    let stopped = ctx.take_service_state_snapshot().unwrap().unwrap();
    assert_eq!(stopped["recording"], false);
    assert_eq!(stopped["output"], saved_path);
    assert_eq!(saved.raw_len(), 1);
    std::fs::remove_dir_all(videos).unwrap();
}

#[test]
fn bundled_brightness_provider_reads_and_controls_the_backlight() {
    let script =
        bundled_backend_script("../../../../modules/backend/backlight-brightness/src/main.luau");
    let mut ctx = BackendScriptContext::new("@mesh/backlight-brightness");
    ctx.load_script(&script).unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(
            r#"
exec_calls = {}
mesh.exec = function(program, args)
    exec_calls[#exec_calls + 1] = { program = program, args = args }
    if args[1] == "-m" then
        return {
            success = true,
            stdout = "amdgpu_bl2,backlight,128,50%,255\n",
            stderr = "",
            code = 0,
        }
    end
    return { success = true, stdout = "", stderr = "", code = 0 }
end
"#,
        )
        .exec()
        .unwrap();

    let initial = ctx.call_init().unwrap().unwrap();
    assert_eq!(
        initial.get("available").and_then(|v| v.as_bool()),
        Some(true)
    );
    assert_eq!(initial.get("level").and_then(|v| v.as_f64()), Some(50.0));

    let outcome = ctx
        .run_command_finished("increase", &serde_json::json!({ "amount": 5 }))
        .unwrap();
    assert_eq!(
        outcome.result,
        serde_json::json!({ "ok": true, "error": "" })
    );

    let calls = ctx
        .ensure_lua()
        .unwrap()
        .globals()
        .get::<Table>("exec_calls")
        .unwrap();
    assert_eq!(calls.raw_len(), 2);
    let set_call = calls.get::<Table>(2).unwrap();
    assert_eq!(set_call.get::<String>("program").unwrap(), "brightnessctl");
    let args = set_call.get::<Table>("args").unwrap();
    assert_eq!(args.get::<String>(1).unwrap(), "set");
    assert_eq!(args.get::<String>(2).unwrap(), "5.0%+");
    assert_eq!(
        outcome
            .state
            .as_ref()
            .and_then(|state| state.get("level"))
            .and_then(|level| level.as_f64()),
        Some(55.0),
        "a successful brightness write should publish optimistic state"
    );
}

#[test]
fn bundled_brightness_provider_ignores_devices_that_are_not_a_backlight() {
    let script =
        bundled_backend_script("../../../../modules/backend/backlight-brightness/src/main.luau");
    let mut ctx = BackendScriptContext::new("@mesh/backlight-brightness");
    ctx.load_script(&script).unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(
            r#"
device = "input19::kana,leds,0,0%,1\n"
writes, polls, watched = 0, {}, {}
mesh.exec = function(_, args)
    if args[1] ~= "-m" then writes += 1 end
    return { success = true, stdout = device, stderr = "", code = 0 }
end
mesh.service.set_poll_interval = function(ms) polls[#polls + 1] = ms end
mesh.watch_path = function(path)
    watched[#watched + 1] = path
    return { program = path }
end
"#,
        )
        .exec()
        .unwrap();

    let initial = ctx.call_init().unwrap().unwrap();
    assert_eq!(initial["available"], false);
    let outcome = ctx
        .run_command_finished("set", &serde_json::json!({ "level": 50 }))
        .unwrap();
    assert_eq!(outcome.result["ok"], false);

    let globals = ctx.ensure_lua().unwrap().globals();
    assert_eq!(globals.get::<u32>("writes").unwrap(), 0, "the LED is left alone");
    assert_eq!(globals.get::<Vec<u32>>("polls").unwrap(), [60_000]);

    globals
        .set("device", "ddcci5,backlight,40,40%,100\n")
        .unwrap();
    let appeared = ctx.run_poll().unwrap().unwrap();
    assert_eq!(appeared["available"], true);
    assert_eq!(appeared["level"].as_f64(), Some(40.0));
    let globals = ctx.ensure_lua().unwrap().globals();
    assert_eq!(
        globals.get::<Vec<String>>("watched").unwrap(),
        ["/sys/class/backlight/ddcci5/actual_brightness"]
    );
    assert_eq!(globals.get::<Vec<u32>>("polls").unwrap(), [60_000, 60_000]);
}

/// Runs the provider against a `device` line (empty: brightnessctl fails) and
/// records its writes, poll intervals and watched paths.
fn brightness_provider(device: &str) -> BackendScriptContext {
    let script =
        bundled_backend_script("../../../../modules/backend/backlight-brightness/src/main.luau");
    let mut ctx = BackendScriptContext::new("@mesh/backlight-brightness");
    ctx.load_script(&script).unwrap();
    let lua = ctx.ensure_lua().unwrap();
    lua.globals().set("initial_device", device).unwrap();
    // Luau caches a global that its chunk never assigns.
    lua.load(
        r#"
device = initial_device
writes, polls, watched = 0, {}, {}
mesh.exec = function(_, args)
    if args[1] ~= "-m" then writes += 1 end
    return { success = device ~= "", stdout = device, stderr = "", code = 0 }
end
mesh.service.set_poll_interval = function(ms) polls[#polls + 1] = ms end
mesh.watch_path = function(path)
    watched[#watched + 1] = path
    return { program = path }
end
"#,
    )
    .exec()
    .unwrap();
    ctx
}

const BACKLIGHT: &str = "ddcci5,backlight,40,40%,100\n";
const BACKLIGHT_WATCH: &str = "/sys/class/backlight/ddcci5/actual_brightness";

#[test]
fn bundled_brightness_provider_recovers_from_one_failed_read() {
    let mut ctx = brightness_provider(BACKLIGHT);
    ctx.call_init().unwrap();
    let set_device = |ctx: &mut BackendScriptContext, device: &str| {
        ctx.ensure_lua().unwrap().globals().set("device", device).unwrap();
    };

    set_device(&mut ctx, "");
    let failed = ctx.run_poll().unwrap().unwrap();
    assert_eq!(failed["available"], false);
    let polls: Vec<u32> = ctx.ensure_lua().unwrap().globals().get("polls").unwrap();
    assert_eq!(polls, [60_000, 2_000], "the next read does not wait a minute");

    set_device(&mut ctx, BACKLIGHT);
    let outcome = ctx
        .run_command_finished("increase", &serde_json::json!({ "amount": 10 }))
        .unwrap();
    assert_eq!(outcome.result["ok"], true);
    assert_eq!(outcome.state.unwrap()["level"].as_f64(), Some(50.0));
    let writes: u32 = ctx.ensure_lua().unwrap().globals().get("writes").unwrap();
    assert_eq!(writes, 1);
}

#[test]
fn bundled_brightness_provider_watches_a_backlight_that_returns() {
    let mut ctx = brightness_provider(BACKLIGHT);
    ctx.call_init().unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(format!(
            r#"
device = "input19::kana,leds,0,0%,1\n"
on_stream_closed(self, "{BACKLIGHT_WATCH}", true)
"#
        ))
        .exec()
        .unwrap();
    ctx.run_poll().unwrap();
    let polls: Vec<u32> = ctx.ensure_lua().unwrap().globals().get("polls").unwrap();
    assert_eq!(polls.last(), Some(&60_000), "nothing is left to poll for");

    ctx.ensure_lua().unwrap().globals().set("device", BACKLIGHT).unwrap();
    let returned = ctx.run_poll().unwrap().unwrap();
    assert_eq!(returned["available"], true);
    let watched: Vec<String> = ctx.ensure_lua().unwrap().globals().get("watched").unwrap();
    assert_eq!(watched, [BACKLIGHT_WATCH, BACKLIGHT_WATCH]);
}

#[test]
fn stream_hooks_that_return_false_skip_the_state_snapshot() {
    let mut ctx = BackendScriptContext::new("@test/stream-unchanged");
    ctx.load_script(
        r#"
state = { count = 0 }
function start(self) end
function on_stream_line(self, _program, line)
    if line == "noise" then return false end
    if line == "emit" then
        mesh.service.emit({ count = 99 })
        return false
    end
    state.count += 1
end
"#,
    )
    .unwrap();
    ctx.call_init().unwrap();
    let mut run = |lines: &[&str]| {
        let lines: Vec<String> = lines.iter().map(|line| line.to_string()).collect();
        ctx.run_stream_batch("test", &lines).unwrap()
    };
    assert!(run(&["noise", "noise"]).is_none());
    assert_eq!(run(&["noise", "count", "noise"]).unwrap()["count"], 1);
    assert_eq!(run(&["emit"]).unwrap()["count"], 99);
}

#[test]
fn hyprland_apps_ignores_repeated_focus_events_for_the_focused_window() {
    let script = bundled_backend_script("../../../../modules/backend/hyprland-apps/src/main.luau");
    let mut ctx = BackendScriptContext::new("@mesh/hyprland-apps");
    ctx.load_script(&script).unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(
            r#"
queries = 0
active = "0x1"
mesh.config = function() return { pinned = {} } end
mesh.read_file = function() return { success = false } end
mesh.socket_stream = function() return { program = "socket" } end
mesh.socket_request = function(_path, request)
    queries += 1
    if request == "j/clients" then
        return { success = true, response = '[{"class":"a","address":"0x1"},{"class":"b","address":"0x2"}]' }
    end
    return { success = true, response = '{"address":"' .. active .. '"}' }
end
mesh.exec = function(_program, args)
    local instance = args[2]:find("HYPRLAND_INSTANCE_SIGNATURE", 1, true)
    return { success = true, stdout = instance and "instance" or "/share" }
end
"#,
        )
        .exec()
        .unwrap();
    ctx.call_init().unwrap();
    let globals = ctx.ensure_lua().unwrap().globals();
    let queries = |globals: &Table| globals.get::<usize>("queries").unwrap();
    let settled = queries(&globals);
    assert_eq!(settled, 2);

    let repeated = ["windowtitlev2>>1,spinner", "activewindowv2>>1"].map(String::from);
    assert!(
        ctx.run_stream_batch("socket", &repeated).unwrap().is_none(),
        "an unchanged list is not converted again"
    );
    assert_eq!(queries(&globals), settled, "a title change repeats the focus event");

    globals.set("active", "0x2").unwrap();
    let state = ctx
        .run_stream_batch("socket", &["activewindowv2>>2".to_string()])
        .unwrap()
        .unwrap();
    assert!(queries(&globals) > settled);
    assert_eq!(state["apps"][0]["focused"], false);
    assert_eq!(state["apps"][1]["focused"], true);
}

#[test]
fn hyprland_apps_keeps_indexed_pins_and_activates_current_windows() {
    let script = bundled_backend_script("../../../../modules/backend/hyprland-apps/src/main.luau");
    let mut ctx = BackendScriptContext::new("@mesh/hyprland-apps");
    ctx.load_script(&script).unwrap();
    let lua = ctx.ensure_lua().unwrap();
    lua.load(r#"
local clients = '[{"class":"editor","address":"0x2","focusHistoryID":2},{"class":"editor","address":"0x1","focusHistoryID":0}]'
active = "{}"
online = true
pins = { "editor" }
mesh.config = function() return { pinned = pins } end
mesh.read_file = function(path)
    local id = path:match("/applications/([%w]+)%.desktop$")
    assert(id == "editor" or id == "viewer")
    return { success = true, contents = "[Desktop Entry]\nExec=" .. id .. "\nIcon=/icons/" .. id }
end
mesh.exec = function(program, args)
    if program == "hyprctl" then
        if args[1] == "clients" and pause_query then
            pause_query = false
            coroutine.yield()
        end
        if args[1] == "dispatch" then
            last_action = args[2]
            return { success = true, stderr = "" }
        end
        return { success = online, stdout = args[1] == "clients" and clients or active }
    end
    local output = ""
    if args[2]:find("ls ", 1, true) then
        task.sleep(0)
        output = "viewer.desktop\neditor.desktop"
    elseif args[2]:find("XDG_DATA_HOME", 1, true) then output = "/share"
    elseif args[2]:find("HYPRLAND_INSTANCE_SIGNATURE", 1, true) then output = "instance" end
    return { success = true, stdout = output }
end
mesh.socket_stream = function() return nil end
mesh.launch_app = function(id)
    last_action = "launch " .. id
    return { ok = true }
end
"#).exec().unwrap();
    assert!(
        ctx.call_init().unwrap().is_none(),
        "start indexes installed entries before it publishes, so it is still pending"
    );
    let indexed = ctx.run_due_tasks(std::time::Instant::now());
    assert!(indexed.errors.is_empty(), "{:?}", indexed.errors);
    let indexed = indexed.state.unwrap();
    assert_eq!(indexed["apps"][0]["pinned"], true);
    let editor = &indexed["installed"][0];
    let viewer = &indexed["installed"][1];
    assert_eq!(editor["id"], "editor");
    assert_eq!(editor["pinned"], true);
    assert_eq!(editor["running"], true);
    assert_eq!(editor["windows"], 2);
    assert_eq!(viewer["id"], "viewer");
    assert_eq!(viewer["pinned"], false);
    assert_eq!(viewer["running"], false);

    fn activate(ctx: &mut BackendScriptContext, id: &str, expected: &str) {
        let outcome = ctx
            .run_command_finished("activate", &serde_json::json!({ "id": id }))
            .unwrap();
        assert_eq!(outcome.result["ok"], true);
        let action: String = ctx
            .ensure_lua()
            .unwrap()
            .globals()
            .get("last_action")
            .unwrap();
        assert_eq!(action, expected);
    }
    let refresh = ctx
        .ensure_lua()
        .unwrap()
        .load(
            r#"
pause_query = true
local thread = coroutine.create(on_poll)
assert(coroutine.resume(thread))
assert(coroutine.status(thread) == "suspended")
return function()
    assert(coroutine.resume(thread))
    assert(coroutine.status(thread) == "dead")
end
"#,
        )
        .eval::<Function>()
        .unwrap();
    activate(
        &mut ctx,
        "editor",
        r#"hl.dsp.focus({ window = "address:0x1" })"#,
    );
    refresh.call::<()>(()).unwrap();
    activate(&mut ctx, "viewer", "launch viewer");
    ctx.ensure_lua()
        .unwrap()
        .load(r#"active = '{"address":"0x1"}'; pins = { "viewer" }"#)
        .exec()
        .unwrap();
    let focused = ctx.run_poll().unwrap().unwrap();
    assert_eq!(focused["installed"][0]["focused"], true);
    assert_eq!(focused["installed"][0]["pinned"], false);
    assert_eq!(focused["installed"][1]["pinned"], true);
    activate(
        &mut ctx,
        "editor",
        r#"hl.dsp.focus({ window = "address:0x2" })"#,
    );

    ctx.ensure_lua()
        .unwrap()
        .globals()
        .set("online", false)
        .unwrap();
    let interrupted = ctx.run_poll().unwrap().unwrap();
    assert_eq!(interrupted["available"], true, "one failed query keeps the dock's apps");
    assert_eq!(interrupted["apps"], focused["apps"]);
    assert_eq!(ctx.poll_interval_ms(), 1000, "and retries soon");
    ctx.run_poll().unwrap();
    let disconnected = ctx.run_poll().unwrap().unwrap();
    assert_eq!(disconnected["available"], false);
    assert_eq!(disconnected["installed"][0]["running"], false);
    assert_eq!(disconnected["installed"][1]["pinned"], true);
    activate(&mut ctx, "editor", "launch editor");
}

#[test]
fn hyprland_workspace_command_waits_for_event_state_instead_of_rereading() {
    let script = bundled_backend_script("../../../../modules/backend/hyprland-wm/src/main.luau");
    let mut ctx = BackendScriptContext::new("@mesh/hyprland-wm");
    ctx.load_script(&script).unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(
            r#"
exec_calls = {}
mesh.exec = function(program, args)
    exec_calls[#exec_calls + 1] = { program = program, args = args }
    return { success = true, stdout = "", stderr = "" }
end
"#,
        )
        .exec()
        .unwrap();

    let outcome = ctx
        .run_command_finished("focus-workspace", &serde_json::json!({ "id": 2 }))
        .unwrap();

    assert_eq!(
        outcome.result,
        serde_json::json!({ "ok": true, "error": "" })
    );
    let calls = ctx
        .ensure_lua()
        .unwrap()
        .globals()
        .get::<Table>("exec_calls")
        .unwrap();
    assert_eq!(
        calls.raw_len(),
        1,
        "workspace dispatch must not synchronously spawn three state queries"
    );
    let call = calls.get::<Table>(1).unwrap();
    assert_eq!(call.get::<String>("program").unwrap(), "hyprctl");
    let args = call.get::<Table>("args").unwrap();
    assert_eq!(args.get::<String>(1).unwrap(), "dispatch");
    assert_eq!(
        args.get::<String>(2).unwrap(),
        "hl.dsp.focus({ workspace = \"2\" })"
    );
    assert_eq!(args.raw_len(), 2);
    assert_eq!(
        outcome
            .state
            .as_ref()
            .and_then(|state| state.get("active_workspace"))
            .and_then(|workspace| workspace.as_u64()),
        Some(1),
        "the event stream remains responsible for publishing confirmed state"
    );
}

#[test]
fn hyprland_stream_events_query_only_missing_fields_and_emit_selectively() {
    let script = bundled_backend_script("../../../../modules/backend/hyprland-wm/src/main.luau");
    let mut ctx = BackendScriptContext::new("@mesh/hyprland-wm");
    ctx.load_script(&script).unwrap();
    ctx.ensure_lua().unwrap()
        .load(
            r#"
exec_calls = {}
mesh.service.can_exec = function(program, _args)
    return program == "nc"
end
mesh.exec_stream = function(_program, _args)
    return true
end
mesh.wayland_subscribe = function(_kind)
    return { program = "wayland:workspace" }
end
mesh.exec = function(program, args)
    exec_calls[#exec_calls + 1] = { program = program, args = args }
    if program == "sh" then
        local command = args[2] or ""
        if string.find(command, "HYPRLAND_INSTANCE_SIGNATURE", 1, true) then
            return { success = true, stdout = "test-instance", stderr = "", code = 0 }
        end
        if string.find(command, "XDG_RUNTIME_DIR", 1, true) then
            return { success = true, stdout = "/run/user/1000", stderr = "", code = 0 }
        end
        return { success = true, stdout = "ok", stderr = "", code = 0 }
    end
    if args[1] == "activeworkspace" then
        return { success = true, stdout = '{"id":3}', stderr = "", code = 0 }
    end
    if args[1] == "activewindow" then
        return { success = true, stdout = '{"class":"kitty","title":"before"}', stderr = "", code = 0 }
    end
    if args[1] == "workspaces" then
        return { success = true, stdout = '[{"id":3,"name":"3","windows":1}]', stderr = "", code = 0 }
    end
    return { success = false, stdout = "", stderr = "unexpected call", code = 1 }
end
"#,
        )
        .exec()
        .unwrap();

    ctx.call_init().unwrap();
    ctx.run_stream_batch(
        "wayland:workspace",
        &[
            r#"{"event":"added","id":7}"#,
            r#"{"event":"name","id":7,"value":"3"}"#,
            r#"{"event":"coordinates","id":7,"value":[3]}"#,
            r#"{"event":"state","id":7,"value":1}"#,
            r#"{"event":"done"}"#,
        ]
        .map(String::from),
    )
    .unwrap();
    ctx.drain_events();
    ctx.ensure_lua()
        .unwrap()
        .load("exec_calls = {}")
        .exec()
        .unwrap();

    let title_state = ctx
        .run_stream_batch("nc", &["activewindow>>kitty,⠸ mesh, build".to_string()])
        .unwrap()
        .unwrap();
    let calls = ctx
        .ensure_lua()
        .unwrap()
        .globals()
        .get::<Table>("exec_calls")
        .unwrap();
    assert_eq!(
        calls.raw_len(),
        0,
        "activewindow payload must not spawn state queries"
    );
    assert_eq!(
        title_state["active_window"]["title"],
        serde_json::json!("⠸ mesh, build")
    );
    let events = ctx.drain_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].name, "WindowChanged");

    let focus = ["activewindow>>kitty,⠼ mesh, build", "activewindowv2>>5550"].map(String::from);
    ctx.run_stream_batch("nc", &focus).unwrap();
    let after_focus = calls.raw_len();
    ctx.run_stream_batch("nc", &focus).unwrap();
    assert_eq!(
        calls.raw_len(),
        after_focus,
        "a title change repeats activewindowv2 for the window already focused"
    );
    ctx.drain_events();
    let calls = {
        let globals = ctx.ensure_lua().unwrap().globals();
        ctx.ensure_lua().unwrap().load("exec_calls = {}").exec().unwrap();
        globals.get::<Table>("exec_calls").unwrap()
    };

    let workspace_state = ctx
        .run_stream_batch("nc", &["workspacev2>>4,code".to_string()])
        .unwrap()
        .unwrap();
    assert_eq!(workspace_state["active_workspace"], serde_json::json!(4));
    assert_eq!(calls.raw_len(), 0);
    let events = ctx.drain_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].name, "WorkspaceChanged");

    let rapid_state = ctx
        .run_stream_batch(
            "nc",
            &[
                "workspacev2>>5,work".to_string(),
                "workspacev2>>2,code".to_string(),
                "workspacev2>>3,chat".to_string(),
            ],
        )
        .unwrap()
        .unwrap();
    assert_eq!(rapid_state["active_workspace"], serde_json::json!(3));
    let rapid_events = ctx.drain_events();
    assert_eq!(rapid_events.len(), 3);
    assert_eq!(
        rapid_events
            .iter()
            .map(|event| event.payload["id"].clone())
            .collect::<Vec<_>>(),
        vec![
            serde_json::json!(5),
            serde_json::json!(2),
            serde_json::json!(3)
        ]
    );

    let catalog_state = ctx
        .run_stream_batch(
            "nc",
            &["openwindow>>abc,4,kitty,another window".to_string()],
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        calls.raw_len(),
        0,
        "workspace lists come from ext-workspace or the request socket, never hyprctl"
    );
    assert_eq!(catalog_state["active_workspace"], serde_json::json!(3));
    assert!(ctx.drain_events().is_empty());
}

#[test]
fn hyprland_reads_workspaces_from_ext_workspace_records() {
    let script = bundled_backend_script("../../../../modules/backend/hyprland-wm/src/main.luau");
    let mut ctx = BackendScriptContext::new("@mesh/hyprland-wm");
    ctx.load_script(&script).unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(
            r#"
exec_calls = {}
mesh.wayland_subscribe = function(kind)
    assert(kind == "workspace")
    return { program = "wayland:workspace" }
end
mesh.exec = function(program, args)
    exec_calls[#exec_calls + 1] = { program = program, args = args }
    return { success = false, stdout = "", stderr = "", code = 1 }
end
"#,
        )
        .exec()
        .unwrap();
    ctx.call_init().unwrap();
    ctx.drain_events();

    let records = [
        r#"{"event":"group-added","id":10}"#,
        r#"{"event":"group-added","id":11}"#,
        r#"{"event":"added","id":1}"#,
        r#"{"event":"name","id":1,"value":"1"}"#,
        r#"{"event":"coordinates","id":1,"value":[1]}"#,
        r#"{"event":"state","id":1,"value":1}"#,
        r#"{"event":"added","id":2}"#,
        r#"{"event":"name","id":2,"value":"notes"}"#,
        r#"{"event":"coordinates","id":2,"value":[4294965959]}"#,
        r#"{"event":"state","id":2,"value":2}"#,
        r#"{"event":"added","id":3}"#,
        r#"{"event":"name","id":3,"value":"special:chat"}"#,
        r#"{"event":"coordinates","id":3,"value":[4294967197]}"#,
        r#"{"event":"state","id":3,"value":4}"#,
        r#"{"event":"added","id":4}"#,
        r#"{"event":"name","id":4,"value":"2"}"#,
        r#"{"event":"coordinates","id":4,"value":[2]}"#,
        r#"{"event":"state","id":4,"value":1}"#,
        r#"{"event":"group-workspace-enter","id":10,"workspace":1}"#,
        r#"{"event":"done"}"#,
    ]
    .map(String::from);
    let state = ctx
        .run_stream_batch("wayland:workspace", &records)
        .unwrap()
        .unwrap();
    assert_eq!(state["available"], serde_json::json!(true));
    assert_eq!(state["active_workspace"], serde_json::json!(1));
    let workspaces = state["workspaces"].as_array().unwrap();
    let ids: Vec<_> = workspaces.iter().map(|w| w["id"].clone()).collect();
    assert_eq!(ids, [serde_json::json!(-1337), serde_json::json!(1), serde_json::json!(2)]);
    assert_eq!(workspaces[0]["name"], serde_json::json!("notes"));
    assert_eq!(workspaces[0]["urgent"], serde_json::json!(true));
    assert!(workspaces[0].get("index").is_none_or(serde_json::Value::is_null));
    assert_eq!(workspaces[1]["focused"], serde_json::json!(true));
    assert_eq!(workspaces[1]["visible"], serde_json::json!(true));
    assert_eq!(workspaces[2]["focused"], serde_json::json!(false));
    assert_eq!(workspaces[2]["visible"], serde_json::json!(true));
    assert_eq!(workspaces[2]["windows"], serde_json::json!(0));

    ctx.drain_events();
    let switched = ctx
        .run_stream_batch(
            "wayland:workspace",
            &[
                r#"{"event":"state","id":1,"value":0}"#,
                r#"{"event":"state","id":2,"value":1}"#,
                r#"{"event":"done"}"#,
            ]
            .map(String::from),
        )
        .unwrap()
        .unwrap();
    assert_eq!(switched["active_workspace"], serde_json::json!(-1337));
    let events = ctx.drain_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].name, "WorkspaceChanged");
    assert_eq!(events[0].payload["id"], serde_json::json!(-1337));

    let calls = ctx
        .ensure_lua()
        .unwrap()
        .globals()
        .get::<Table>("exec_calls")
        .unwrap();
    for index in 1..=calls.raw_len() {
        let args = calls.get::<Table>(index).unwrap().get::<Table>("args").unwrap();
        let first: String = args.get(1).unwrap_or_default();
        assert!(
            first != "workspaces" && first != "activeworkspace",
            "workspace state must not be read through hyprctl"
        );
    }
}

#[test]
fn bundled_backend_scripts_expose_required_host_api_surface() {
    for (module_id, path) in [
        (
            "@mesh/pipewire-audio",
            "../../../../modules/backend/pipewire-audio/src/main.luau",
        ),
        (
            "@mesh/pulseaudio-audio",
            "../../../../modules/backend/pulseaudio-audio/src/main.luau",
        ),
        (
            "@mesh/networkmanager",
            "tests/fixtures/networkmanager-network/src/main.luau",
        ),
        (
            concat!("@mesh/", "upo", "wer"),
            concat!(
                "../../../../modules/backend/",
                "upo",
                "wer-power/src/main.luau"
            ),
        ),
        (
            "@mesh/backlight-brightness",
            "../../../../modules/backend/backlight-brightness/src/main.luau",
        ),
        (
            "@mesh/shell-theme",
            "tests/fixtures/shell-theme/src/main.luau",
        ),
        (
            "@mesh/device-info",
            "../../../../modules/backend/device-info/src/main.luau",
        ),
    ] {
        let script = bundled_backend_script(path);
        let mut ctx =
            BackendScriptContext::new_with_settings(module_id, serde_json::json!({ "demo": true }));
        ctx.load_script(&script).unwrap();
        ctx.call_init().unwrap();

        let mesh = ctx
            .ensure_lua()
            .unwrap()
            .globals()
            .get::<Table>("mesh")
            .unwrap();
        let service = mesh.get::<Table>("service").unwrap();
        let log = mesh.get::<Table>("log").unwrap();

        assert!(
            mesh.get::<Function>("exec").is_ok(),
            "{module_id} missing mesh.exec"
        );
        assert!(
            mesh.get::<Function>("exec_shell").is_err(),
            "{module_id} unexpectedly exposes mesh.exec_shell"
        );
        assert!(
            mesh.get::<Function>("config").is_ok(),
            "{module_id} missing mesh.config"
        );
        assert!(
            service.get::<Function>("emit").is_ok(),
            "{module_id} missing mesh.service.emit"
        );
        assert!(
            service.get::<Function>("emit_unavailable").is_ok(),
            "{module_id} missing mesh.service.emit_unavailable"
        );
        assert!(
            service.get::<Function>("set_poll_interval").is_ok(),
            "{module_id} missing mesh.service.set_poll_interval"
        );
        assert!(
            service.get::<Function>("payload").is_ok(),
            "{module_id} missing mesh.service.payload"
        );
        assert!(
            log.get::<Function>("debug").is_ok(),
            "{module_id} missing mesh.log.debug"
        );
        assert!(
            log.get::<Function>("info").is_ok(),
            "{module_id} missing mesh.log.info"
        );
        assert!(
            log.get::<Function>("warn").is_ok(),
            "{module_id} missing mesh.log.warn"
        );
        assert!(
            log.get::<Function>("error").is_ok(),
            "{module_id} missing mesh.log.error"
        );
    }
}

#[test]
fn bundled_pulseaudio_backend_does_not_restore_high_frequency_exec_polling() {
    let script =
        bundled_backend_script("../../../../modules/backend/pulseaudio-audio/src/main.luau");
    assert!(
        script.contains("mesh.exec_stream(\"pactl\", { \"subscribe\" })"),
        "PulseAudio should consume pactl's event stream instead of polling for every change"
    );

    let mut ctx = BackendScriptContext::new("@mesh/pulseaudio-audio");
    ctx.load_script(&script).unwrap();
    ctx.call_init().unwrap();

    assert!(
        ctx.poll_interval_ms() >= 250,
        "PulseAudio fallback polling must stay at or above 250ms to avoid spawning two pactl processes every 100ms"
    );
}

#[test]
fn bundled_pipewire_backend_skips_successful_write_readback_when_streaming() {
    let script = bundled_backend_script("../../../../modules/backend/pipewire-audio/src/main.luau");
    let mut ctx = BackendScriptContext::new_with_capabilities(
        "@mesh/pipewire-audio",
        [
            "exec.argv:pw-mon:[\"--hide-props\",\"--hide-params\",\"--print-separator\"]"
                .to_string(),
        ],
    );
    ctx.load_script(&script).unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(
            r#"
exec_calls = {}
mesh.exec_stream = function(program, _args)
    return program == "pw-mon" and { program = program } or false
end
mesh.exec = function(program, args)
    exec_calls[#exec_calls + 1] = { program = program, args = args }
    return { success = true, stdout = "", stderr = "", code = 0 }
end
"#,
        )
        .exec()
        .unwrap();

    ctx.call_init().unwrap();
    let outcome = ctx
        .run_command_finished("set-volume", &serde_json::json!({ "percent": 72 }))
        .unwrap();
    assert_eq!(outcome.result["ok"], serde_json::json!(true));

    let calls = ctx
        .ensure_lua()
        .unwrap()
        .globals()
        .get::<Table>("exec_calls")
        .unwrap();
    assert_eq!(
        calls.raw_len(),
        1,
        "streaming writes must not reread volume"
    );
    let call = calls.get::<Table>(1).unwrap();
    assert_eq!(call.get::<String>("program").unwrap(), "wpctl");
    assert_eq!(
        call.get::<Table>("args").unwrap().get::<String>(1).unwrap(),
        "set-volume"
    );
}

#[test]
fn bundled_audio_toggle_reads_the_result_even_with_a_monitor() {
    let mut ctx = BackendScriptContext::new_with_capabilities(
        "@mesh/pipewire-audio",
        ["pipewire.observe".to_string()],
    );
    ctx.set_event_registry(audio_event_registry());
    ctx.load_script(&bundled_backend_script(
        "../../../../modules/backend/pipewire-audio/src/main.luau",
    ))
    .unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(
            r#"
local muted = false
mesh.pipewire_subscribe = function() return { program = "pipewire" } end
mesh.exec = function(_, args)
    if args[1] == "set-mute" then muted = not muted end
    local output = "Volume: 0.51" .. (muted and " [MUTED]" or "")
    return { success = true, stdout = output, stderr = "", code = 0 }
end
"#,
        )
        .exec()
        .unwrap();
    ctx.call_init().unwrap();
    ctx.run_poll().unwrap();
    for muted in [true, false] {
        let outcome = ctx
            .run_command_finished("toggle-mute", &serde_json::json!({}))
            .unwrap();
        let state = outcome.state.expect("mute must publish state");
        assert_eq!(state.get("muted").and_then(|v| v.as_bool()), Some(muted));
    }
}

#[test]
fn bundled_pulseaudio_backend_skips_successful_write_readback_when_streaming() {
    let script =
        bundled_backend_script("../../../../modules/backend/pulseaudio-audio/src/main.luau");
    let mut ctx = BackendScriptContext::new("@mesh/pulseaudio-audio");
    ctx.load_script(&script).unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(
            r#"
exec_calls = {}
mesh.exec_stream = function(program, _args)
    return program == "pactl"
end
mesh.exec = function(program, args)
    exec_calls[#exec_calls + 1] = { program = program, args = args }
    return { success = true, stdout = "", stderr = "", code = 0 }
end
"#,
        )
        .exec()
        .unwrap();

    ctx.call_init().unwrap();
    let outcome = ctx
        .run_command_finished("set-volume", &serde_json::json!({ "percent": 72 }))
        .unwrap();
    assert_eq!(outcome.result["ok"], serde_json::json!(true));

    let calls = ctx
        .ensure_lua()
        .unwrap()
        .globals()
        .get::<Table>("exec_calls")
        .unwrap();
    assert_eq!(
        calls.raw_len(),
        1,
        "streaming writes must not reread volume"
    );
    let call = calls.get::<Table>(1).unwrap();
    assert_eq!(call.get::<String>("program").unwrap(), "pactl");
    assert_eq!(
        call.get::<Table>("args").unwrap().get::<String>(1).unwrap(),
        "set-sink-volume"
    );
}

#[test]
fn emit_json_accepts_explicit_string() {
    let mut ctx = BackendScriptContext::new_with_capabilities(
        "@test/backend",
        ["exec.argv:printf:[\"*\"]".into()],
    );
    ctx.load_script(
        "function start()\nend\nfunction on_poll()\nlocal r = mesh.exec(\"printf\", {\"{\\\"available\\\":true,\\\"percent\\\":65}\"})\nmesh.service.emit_json(r.stdout)\nend",
    )
    .unwrap();
    let payload = settled_poll(&mut ctx);
    assert_eq!(
        payload.get("available").and_then(|v| v.as_bool()),
        Some(true)
    );
    assert_eq!(payload.get("percent").and_then(|v| v.as_u64()), Some(65));
}

#[test]
fn emit_json_accepts_lua_table() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        "function start()\nend\nfunction on_poll()\nmesh.service.emit_json({ available = true, percent = 65 })\nend",
    )
    .unwrap();
    let payload = ctx.run_poll().unwrap().unwrap();
    assert_eq!(
        payload.get("available").and_then(|v| v.as_bool()),
        Some(true)
    );
    assert_eq!(payload.get("percent").and_then(|v| v.as_u64()), Some(65));
}

#[test]
fn emit_json_nil_uses_current_command_payload() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        "function start()\nend\nfunction on_command_echo_current()\nmesh.service.emit_json(nil)\nend",
    )
    .unwrap();
    let payload = ctx.run_command(
        "echo-current",
        &serde_json::json!({ "percent": 55, "muted": false }),
    );
    let payload = payload.unwrap().unwrap();
    assert_eq!(payload.get("percent").and_then(|v| v.as_u64()), Some(55));
    assert_eq!(payload.get("muted").and_then(|v| v.as_bool()), Some(false));
}

#[test]
fn emit_json_rejects_invalid_json_string() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script("function start()\nend").unwrap();
    ctx.call_init().unwrap();

    let globals = ctx.ensure_lua().unwrap().globals();
    let mesh = globals.get::<mlua::Table>("mesh").unwrap();
    let service = mesh.get::<mlua::Table>("service").unwrap();
    let emit_json = service.get::<Function>("emit_json").unwrap();

    let err = emit_json.call::<()>("{not-json}").unwrap_err();
    assert!(err.to_string().contains("key must be a string"));
}

#[test]
fn bad_emit_json_does_not_emit_stale_state() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        "function start()\nend\nfunction on_poll()\nmesh.service.emit({ ok = true })\nend\nfunction on_command_bad_emit_json()\nmesh.service.emit_json('{not-json}')\nend",
    )
    .unwrap();
    let first_payload = ctx.run_poll().unwrap().unwrap();
    assert_eq!(
        first_payload.get("ok").and_then(|v| v.as_bool()),
        Some(true)
    );

    let bad_payload = ctx.run_command("bad-emit-json", &serde_json::json!({}));
    assert!(bad_payload.is_err());
}

#[test]
fn emit_resolves_lua_table_payloads() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        "function start()\nend\nfunction on_poll()\nmesh.service.emit({ percent = 42, muted = false })\nend",
    )
    .unwrap();
    let payload = ctx.run_poll().unwrap().unwrap();
    assert_eq!(payload.get("percent").and_then(|v| v.as_u64()), Some(42));
    assert_eq!(payload.get("muted").and_then(|v| v.as_bool()), Some(false));
}

#[test]
fn command_handler_can_read_payload_table() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        "function start()\nend\nfunction on_command_set_volume()\nlocal payload = mesh.service.payload()\nmesh.service.emit({ percent = payload.percent })\nend",
    )
    .unwrap();
    let payload = ctx.run_command("set-volume", &serde_json::json!({ "percent": 55 }));
    assert_eq!(
        payload
            .unwrap()
            .unwrap()
            .get("percent")
            .and_then(|v| v.as_u64()),
        Some(55)
    );
}

#[test]
fn command_helper_name_is_not_a_public_command() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        "function start()\nend\nfunction set_volume()\nmesh.service.emit({ ok = true })\nend",
    )
    .unwrap();
    let payload = ctx.run_command("set-volume", &serde_json::json!({}));
    assert!(payload.unwrap().is_none());
}

#[test]
fn command_registry_validates_arguments_and_blocks_implicit_helpers() {
    let registry = BackendCommandRegistry::from_specs(
        vec![BackendCommandSpec {
            name: "set-volume".to_string(),
            arguments: vec![BackendCommandArgument {
                name: "percent".to_string(),
                type_expr: "int".to_string(),
            }],
            returns: None,
            coalesce: true.into(),
        }],
        std::collections::HashMap::new(),
    );
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.set_command_registry(registry);
    ctx.load_script(
        "function start()\nend\nfunction set_volume()\nerror('helper must remain private')\nend",
    )
    .unwrap();

    let invalid = ctx
        .run_command_finished("set-volume", &serde_json::json!({ "percent": "loud" }))
        .unwrap();
    assert_eq!(
        invalid
            .result
            .get("status")
            .and_then(|value| value.as_str()),
        Some("invalid_arguments")
    );
    assert!(
        ctx.run_command_finished("set-volume", &serde_json::json!({ "percent": 20 }))
            .unwrap()
            .result
            .get("ok")
            .and_then(|value| value.as_bool())
            .is_some_and(|ok| !ok)
    );
}

#[test]
fn backend_command_handler_return_table_becomes_result() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        "state = { percent = 0 }\n\
         function start()\nend\n\
         function on_command_set_volume()\n\
           local payload = mesh.service.payload()\n\
           state = { percent = payload.percent }\n\
           return { ok = true, applied = payload.percent }\n\
         end",
    )
    .unwrap();

    let outcome = ctx
        .run_command_finished("set-volume", &serde_json::json!({ "percent": 67 }))
        .unwrap();

    assert_eq!(
        outcome.result.get("ok").and_then(|v| v.as_bool()),
        Some(true)
    );
    assert_eq!(
        outcome.result.get("applied").and_then(|v| v.as_u64()),
        Some(67)
    );
    assert_eq!(
        outcome
            .state
            .as_ref()
            .and_then(|state| state.get("percent"))
            .and_then(|v| v.as_u64()),
        Some(67)
    );
    assert!(outcome.error.is_none());
}

#[test]
fn backend_command_handler_nil_defaults_to_ok_result() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script("function start()\nend\nfunction on_command_ping()\nend")
        .unwrap();

    let outcome = ctx
        .run_command_finished("ping", &serde_json::json!({}))
        .unwrap();

    assert_eq!(outcome.result, serde_json::json!({ "ok": true }));
    assert!(outcome.state.is_none());
    assert!(outcome.error.is_none());
}

#[test]
fn backend_command_handler_preserves_nil_for_optional_results() {
    let mut ctx = BackendScriptContext::new("@test/typed-results");
    ctx.set_command_registry(BackendCommandRegistry::from_specs(
        [("optional", "float?"), ("acknowledge", "Result")].map(|(name, returns)| {
            BackendCommandSpec {
                name: name.to_string(),
                arguments: Vec::new(),
                returns: Some(returns.to_string()),
                coalesce: false.into(),
            }
        }),
        HashMap::new(),
    ));
    ctx.load_script(
        "function start() end\n\
         function on_command_optional() return nil end\n\
         function on_command_acknowledge() end",
    )
    .unwrap();
    ctx.call_init().unwrap();

    let optional = ctx
        .run_command_finished("optional", &serde_json::json!({}))
        .unwrap();
    assert!(optional.result.is_null());
    let acknowledgement = ctx
        .run_command_finished("acknowledge", &serde_json::json!({}))
        .unwrap();
    assert_eq!(acknowledgement.result, serde_json::json!({ "ok": true }));
}

#[test]
fn backend_command_handler_error_becomes_failed_result() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        "function start()\nend\nfunction on_command_fail()\nerror(\"command boom\")\nend",
    )
    .unwrap();

    let outcome = ctx
        .run_command_finished("fail", &serde_json::json!({}))
        .unwrap();

    assert_eq!(
        outcome.result.get("ok").and_then(|v| v.as_bool()),
        Some(false)
    );
    assert!(
        outcome
            .result
            .get("error")
            .and_then(|v| v.as_str())
            .is_some_and(|message| message.contains("command boom"))
    );
    assert!(outcome.state.is_none());
    assert!(
        outcome
            .error
            .as_deref()
            .is_some_and(|message| message.contains("command boom"))
    );
}

#[test]
fn exec_returns_structured_result() {
    let mut ctx = BackendScriptContext::new_with_capabilities(
        "@test/backend",
        ["exec.argv:printf:[\"*\"]".into()],
    );
    ctx.load_script(
        "function start()\nend\nfunction on_poll()\nlocal result = mesh.exec(\"printf\", {\"hello\"})\nmesh.service.emit({ ok = result.success, stdout = result.stdout })\nend",
    )
    .unwrap();
    let payload = settled_poll(&mut ctx);
    assert_eq!(payload.get("ok").and_then(|v| v.as_bool()), Some(true));
    assert_eq!(
        payload.get("stdout").and_then(|v| v.as_str()),
        Some("hello")
    );
}

#[test]
fn exec_locale_option_needs_its_capability() {
    let script = "function start()\nend\nfunction on_poll()\nlocal ok, result = pcall(mesh.exec, \"printenv\", {\"LC_ALL\"}, { locale = \"sk_SK.UTF-8\" })\nmesh.service.emit({ ok = ok, stdout = ok and result.stdout or \"\" })\nend";

    let mut denied = BackendScriptContext::new_with_capabilities(
        "@test/backend",
        ["exec.argv:printenv:[\"LC_ALL\"]".into()],
    );
    denied.load_script(script).unwrap();
    let payload = denied.run_poll().unwrap().unwrap();
    assert_eq!(payload.get("ok").and_then(|v| v.as_bool()), Some(false));

    let mut granted = BackendScriptContext::new_with_capabilities(
        "@test/backend",
        [
            "exec.argv:printenv:[\"LC_ALL\"]".into(),
            "exec.locale".into(),
        ],
    );
    granted.load_script(script).unwrap();
    let payload = settled_poll(&mut granted);
    assert_eq!(payload.get("ok").and_then(|v| v.as_bool()), Some(true));
    assert_eq!(
        payload.get("stdout").and_then(|v| v.as_str()),
        Some("sk_SK.UTF-8\n")
    );
}

#[test]
fn exec_accepts_program_and_args() {
    let mut ctx = BackendScriptContext::new_with_capabilities(
        "@test/backend",
        ["exec.argv:printf:[\"*\"]".into()],
    );
    ctx.load_script(
        "function start()\nend\nfunction on_poll()\nlocal result = mesh.exec(\"printf\", {\"hello\"})\nmesh.service.emit({ success = result.success, stdout = result.stdout, code = result.code })\nend",
    )
    .unwrap();
    let payload = settled_poll(&mut ctx);
    assert_eq!(payload.get("success").and_then(|v| v.as_bool()), Some(true));
    assert_eq!(
        payload.get("stdout").and_then(|v| v.as_str()),
        Some("hello")
    );
    assert_eq!(payload.get("code").and_then(|v| v.as_i64()), Some(0));
}

#[test]
fn exec_rejects_single_string_command_form() {
    let mut ctx = BackendScriptContext::new_with_capabilities(
        "@test/backend",
        ["exec.argv:printf:[\"*\"]".into()],
    );
    ctx.load_script(
        "function start()\nend\nfunction on_poll()\nlocal ok = pcall(function()\nmesh.exec(\"printf hello\")\nend)\nmesh.service.emit({ rejected = not ok })\nend",
    )
    .unwrap();
    let payload = ctx.run_poll().unwrap().unwrap();
    assert_eq!(
        payload.get("rejected").and_then(|v| v.as_bool()),
        Some(true)
    );
}

#[test]
fn exec_missing_program_returns_failure_table() {
    let mut ctx =
        BackendScriptContext::new_with_capabilities("@test/backend", ["exec.command".into()]);
    ctx.load_script(
        "function start()\nend\nfunction on_poll()\nlocal result = mesh.exec(\"__mesh_missing_command_for_test__\", {})\nmesh.service.emit({ success = result.success, stdout = result.stdout, stderr = result.stderr, code = result.code })\nend",
    )
    .unwrap();
    let payload = settled_poll(&mut ctx);
    assert_eq!(
        payload.get("success").and_then(|v| v.as_bool()),
        Some(false)
    );
    assert_eq!(payload.get("stdout").and_then(|v| v.as_str()), Some(""));
    assert!(
        payload
            .get("stderr")
            .and_then(|v| v.as_str())
            .is_some_and(|stderr| !stderr.is_empty())
    );
    assert!(payload.get("code").is_none());
}

#[test]
fn exec_nonzero_exit_returns_failure_table() {
    let mut ctx = BackendScriptContext::new_with_capabilities(
        "@test/backend",
        ["exec.argv:sh:[\"-c\",\"printf err >&2; exit 7\"]".into()],
    );
    ctx.load_script(
        "function start()\nend\nfunction on_poll()\nlocal result = mesh.exec(\"sh\", {\"-c\", \"printf err >&2; exit 7\"})\nmesh.service.emit({ success = result.success, stdout = result.stdout, stderr = result.stderr, code = result.code })\nend",
    )
    .unwrap();
    let payload = settled_poll(&mut ctx);
    assert_eq!(
        payload.get("success").and_then(|v| v.as_bool()),
        Some(false)
    );
    assert_eq!(payload.get("stdout").and_then(|v| v.as_str()), Some(""));
    assert_eq!(payload.get("stderr").and_then(|v| v.as_str()), Some("err"));
    assert_eq!(payload.get("code").and_then(|v| v.as_i64()), Some(7));
}

#[test]
fn exec_without_program_capability_returns_denied_result() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        "function start()\nend\nfunction on_poll()\nlocal result = mesh.exec(\"printf\", {\"hello\"})\nmesh.service.emit({ success = result.success, stderr = result.stderr, code = result.code })\nend",
    )
    .unwrap();
    let payload = ctx.run_poll().unwrap().unwrap();
    assert_eq!(
        payload.get("success").and_then(|v| v.as_bool()),
        Some(false)
    );
    assert!(
        payload
            .get("stderr")
            .and_then(|v| v.as_str())
            .is_some_and(|stderr| stderr.contains("exec.argv:"))
    );
    assert!(payload.get("code").is_none());
}

#[test]
fn config_returns_backend_settings() {
    let mut ctx = BackendScriptContext::new_with_settings(
        "@test/backend",
        serde_json::json!({
            "enabled": true,
            "nested": {
                "name": "demo",
                "features": ["audio", "network"],
            },
        }),
    );
    ctx.load_script(
        "function start()\nend\nfunction on_poll()\nlocal cfg = mesh.config()\nmesh.service.emit({ enabled = cfg.enabled, name = cfg.nested.name, first_feature = cfg.nested.features[1] })\nend",
    )
    .unwrap();
    let payload = ctx.run_poll().unwrap().unwrap();
    assert_eq!(payload.get("enabled").and_then(|v| v.as_bool()), Some(true));
    assert_eq!(payload.get("name").and_then(|v| v.as_str()), Some("demo"));
    assert_eq!(
        payload.get("first_feature").and_then(|v| v.as_str()),
        Some("audio")
    );
}

#[test]
fn log_level_function_and_aliases_are_callable() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        "function start()\nend\nfunction on_poll()\nmesh.log(\"debug\", \"polling\")\nmesh.log.debug(\"polling\")\nmesh.log(\"info\", \"polling\")\nmesh.log.info(\"polling\")\nmesh.log(\"warn\", \"polling\")\nmesh.log.warn(\"polling\")\nmesh.log(\"error\", \"polling\")\nmesh.log.error(\"polling\")\nmesh.log(\"warning\", \"polling\")\nmesh.service.emit({ ok = true })\nend",
    )
    .unwrap();
    let payload = ctx.run_poll().unwrap().unwrap();
    assert_eq!(payload.get("ok").and_then(|v| v.as_bool()), Some(true));
}

#[test]
fn invalid_log_level_is_non_fatal() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        "function start()\nend\nfunction on_poll()\nmesh.log(\"trace\", \"not public\")\nmesh.service.emit({ ok = true })\nend",
    )
    .unwrap();
    let payload = ctx.run_poll().unwrap().unwrap();
    assert_eq!(payload.get("ok").and_then(|v| v.as_bool()), Some(true));
}

#[test]
fn bad_emit_payload_does_not_emit_stale_state() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        "function start()\nend\nfunction on_poll()\nmesh.service.emit({ ok = true })\nend\nfunction on_command_bad_emit()\nmesh.service.emit(function() end)\nend",
    )
    .unwrap();
    let first_payload = ctx.run_poll().unwrap().unwrap();
    assert_eq!(
        first_payload.get("ok").and_then(|v| v.as_bool()),
        Some(true)
    );

    let bad_payload = ctx.run_command("bad-emit", &serde_json::json!({}));
    assert!(bad_payload.is_err());
}

#[test]
fn capabilities_are_visible_to_backend_scripts() {
    let mut ctx = BackendScriptContext::new_with_capabilities(
        "@test/backend",
        vec!["service.network.control".to_string()],
    );
    ctx.load_script(
        "function start()\nend\nfunction on_poll()\nmesh.service.emit({ allowed = mesh.service.has_capability(\"service.network.control\") })\nend",
    )
    .unwrap();
    let payload = ctx.run_poll().unwrap().unwrap();
    assert_eq!(payload.get("allowed").and_then(|v| v.as_bool()), Some(true));
}

#[test]
fn rejects_backend_script_without_init_entrypoint() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script("function on_poll()\nend").unwrap();
    let err = ctx.call_init().unwrap_err();
    assert!(matches!(err, BackendScriptError::MissingEntrypoint { .. }));
}

#[test]
fn backend_poll_handler_error_returns_runtime_error() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script("function start()\nend\nfunction on_poll()\nerror(\"boom\")\nend")
        .unwrap();

    let err = ctx.run_poll().unwrap_err();
    assert!(matches!(err, BackendScriptError::Runtime { .. }));
    assert!(err.to_string().contains("boom"));
}

#[test]
fn backend_command_handler_error_returns_runtime_error() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        "function start()\nend\nfunction on_command_fail()\nerror(\"command boom\")\nend",
    )
    .unwrap();

    let err = ctx.run_command("fail", &serde_json::json!({})).unwrap_err();
    assert!(matches!(err, BackendScriptError::Runtime { .. }));
    assert!(err.to_string().contains("command boom"));
}

#[test]
fn backend_missing_start_entrypoint_is_reported() {
    // A script without a start() function must produce MissingEntrypoint — not a generic
    // Runtime error — so the shell can emit an InitFailed event with a clear message.
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script("function on_poll()\nend").unwrap();
    let err = ctx.call_init().unwrap_err();
    assert!(
        matches!(err, BackendScriptError::MissingEntrypoint { .. }),
        "expected MissingEntrypoint, got {err:?}"
    );
    assert!(
        err.to_string().contains("start"),
        "error message should name the missing entrypoint: {err}"
    );
}

#[test]
fn backend_host_setup_failure_is_recoverable() {
    let mut ctx = BackendScriptContext::new("@test/backend-host-setup");
    ctx.fail_host_setup_for_test("injected host registration failure");

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        ctx.load_script("function start()\nend")
    }));
    let error = result
        .expect("host setup failure must not panic")
        .expect_err("injected host setup failure should be returned");
    assert!(matches!(error, BackendScriptError::HostSetup { .. }));
    assert!(
        error
            .to_string()
            .contains("injected host registration failure")
    );
}

#[test]
fn backend_state_snapshot_failure_is_reported() {
    // A state global that cannot be serialized to JSON (a Lua function) triggers
    // SnapshotFailed, not a generic Runtime error, so the shell can bucket it correctly.
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        "function start()\n\
           state = function() end\n\
         end",
    )
    .unwrap();
    ctx.call_init().unwrap_err(); // init sets state, snapshot taken after init call fails
    // Directly set up the state as non-serializable after init loads
    let mut ctx2 = BackendScriptContext::new("@test/backend");
    ctx2.load_script("function start()\nend").unwrap();
    ctx2.call_init().unwrap();
    // Inject a non-serializable value into state
    ctx2.ensure_lua()
        .unwrap()
        .globals()
        .set(
            "state",
            ctx2.ensure_lua()
                .unwrap()
                .create_function(|_, ()| Ok(()))
                .unwrap(),
        )
        .unwrap();
    let err = ctx2.take_service_state_snapshot().unwrap_err();
    assert!(
        matches!(err, BackendScriptError::SnapshotFailed { .. }),
        "expected SnapshotFailed, got {err:?}"
    );
    assert!(
        err.to_string().contains("failed to export state snapshot"),
        "error message should identify snapshot stage: {err}"
    );
}

#[test]
fn backend_command_result_conversion_failure_is_reported() {
    // A handler that returns a non-serializable Lua value (a function) triggers
    // CommandResultConversionFailed so the shell can distinguish it from handler errors.
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        "function start()\nstate = { value = 'old' }\nend\n\
         function on_command_bad_result()\n\
           state = { value = 'new' }\n\
           return function() end\n\
         end",
    )
    .unwrap();
    ctx.call_init().unwrap();
    let err = ctx
        .run_command_finished("bad-result", &serde_json::json!({}))
        .unwrap_err();
    assert!(
        matches!(
            err,
            BackendScriptError::CommandResultConversionFailed { .. }
        ),
        "expected CommandResultConversionFailed, got {err:?}"
    );
    assert!(
        err.to_string().contains("failed to convert command result"),
        "error message should identify command-result conversion stage: {err}"
    );
    assert_eq!(
        ctx.take_service_state_snapshot()
            .unwrap()
            .map(super::BackendState::into_payload),
        Some(serde_json::json!({ "value": "new" })),
        "failed result conversion leaves private state intact"
    );
}

#[test]
fn backend_command_runtime_error_becomes_failed_result() {
    // A handler that calls error() at runtime produces a CommandOutcome with ok=false
    // and a populated error field — it does NOT return Err from run_command_with_result.
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        "function start()\nend\n\
         function on_command_fail()\n\
           error(\"handler exploded\")\n\
         end",
    )
    .unwrap();
    ctx.call_init().unwrap();
    let outcome = ctx
        .run_command_finished("fail", &serde_json::json!({}))
        .unwrap();
    assert_eq!(
        outcome.result.get("ok").and_then(|v| v.as_bool()),
        Some(false),
        "runtime error should produce a failed result"
    );
    assert!(
        outcome
            .result
            .get("error")
            .and_then(|v| v.as_str())
            .is_some_and(|message| message.contains("handler exploded")),
        "result error field should carry the handler error message"
    );
    assert!(
        outcome
            .error
            .as_deref()
            .is_some_and(|message| message.contains("handler exploded")),
        "outcome.error should carry the message for lifecycle visibility"
    );
    assert!(
        outcome.state.is_none(),
        "no state should be published on handler error"
    );
}

#[test]
fn reference_media_provider_reads_config_and_exports_state() {
    let script = bundled_backend_script("tests/fixtures/reference-media/src/main.luau");
    let mut ctx = BackendScriptContext::new_with_settings(
        "@mesh/reference-media",
        serde_json::json!({
            "seed_title": "Config Track",
            "seed_artist": "Config Artist",
            "seed_album": "Config Album"
        }),
    );
    ctx.load_script(&script).unwrap();

    let payload = ctx.call_init().unwrap().unwrap();

    // State must include all required media interface fields
    assert_eq!(
        payload.get("available").and_then(|v| v.as_bool()),
        Some(true),
        "reference-media must export available=true on init"
    );
    assert_eq!(
        payload.get("title").and_then(|v| v.as_str()),
        Some("Config Track"),
        "reference-media must seed title from config"
    );
    assert_eq!(
        payload.get("artist").and_then(|v| v.as_str()),
        Some("Config Artist"),
        "reference-media must seed artist from config"
    );
    assert_eq!(
        payload.get("album").and_then(|v| v.as_str()),
        Some("Config Album"),
        "reference-media must seed album from config"
    );
    assert!(
        payload.get("state").and_then(|v| v.as_str()).is_some(),
        "reference-media must export a playback state field"
    );
}

#[test]
fn reference_media_provider_command_updates_state() {
    let script = bundled_backend_script("tests/fixtures/reference-media/src/main.luau");
    let mut ctx = BackendScriptContext::new("@mesh/reference-media");
    ctx.load_script(&script).unwrap();
    ctx.call_init().unwrap();

    // Issue play command — state should transition to playing
    let outcome = ctx
        .run_command_finished("play", &serde_json::json!({ "player_id": "default" }))
        .unwrap();
    assert_eq!(
        outcome.result.get("ok").and_then(|v| v.as_bool()),
        Some(true),
        "play command must return ok=true"
    );
    assert!(
        outcome.error.is_none(),
        "play command must not carry an error"
    );
    let state_after_play = outcome.state.as_ref().expect("play must update state");
    assert_eq!(
        state_after_play.get("state").and_then(|v| v.as_str()),
        Some("playing"),
        "playback state must change to 'playing' after play command"
    );

    // Issue next command — track index should advance
    let next_outcome = ctx
        .run_command_finished("next", &serde_json::json!({ "player_id": "default" }))
        .unwrap();
    assert_eq!(
        next_outcome.result.get("ok").and_then(|v| v.as_bool()),
        Some(true),
        "next command must return ok=true"
    );
    let state_after_next = next_outcome.state.as_ref().expect("next must update state");
    // The second track has a different title than the default first track
    assert_ne!(
        state_after_next.get("title").and_then(|v| v.as_str()),
        Some("Reference Track"),
        "next command must advance to a different track"
    );
}

#[test]
fn run_stream_batch_invokes_on_stream_batch_once_with_full_ordered_batch() {
    let mut ctx = BackendScriptContext::new("@test/stream-batch");
    ctx.load_script(
        "state = { calls = 0, last_program = nil, last_lines = {} }\n\
         function start() end\n\
         function on_stream_batch(self, program, lines)\n\
           state = { calls = state.calls + 1, last_program = program, last_lines = lines }\n\
         end",
    )
    .unwrap();
    ctx.call_init().unwrap();

    let lines = vec![
        "changed:".to_string(),
        "\tid: 47".to_string(),
        "\tobject.serial = \"3\"".to_string(),
    ];
    let snapshot = ctx
        .run_stream_batch("pw-mon", &lines)
        .unwrap()
        .expect("batch should produce a state snapshot");
    assert_eq!(snapshot.get("calls").and_then(|v| v.as_u64()), Some(1));
    assert_eq!(
        snapshot.get("last_program").and_then(|v| v.as_str()),
        Some("pw-mon")
    );
    let received: Vec<String> = snapshot
        .get("last_lines")
        .and_then(|v| v.as_array())
        .expect("lines must be exported as an array")
        .iter()
        .map(|v| v.as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(received, lines);
}

#[test]
fn run_stream_batch_falls_back_to_on_stream_line_per_line() {
    let mut ctx = BackendScriptContext::new("@test/stream-line-fallback");
    ctx.load_script(
        "state = { call_count = 0, lines = {} }\n\
         function start() end\n\
         function on_stream_line(self, program, line)\n\
           state = { call_count = state.call_count + 1, lines = state.lines }\n\
           table.insert(state.lines, line)\n\
         end",
    )
    .unwrap();
    ctx.call_init().unwrap();

    let lines = vec!["changed:".to_string(), "added:".to_string()];
    let snapshot = ctx
        .run_stream_batch("pw-mon", &lines)
        .unwrap()
        .expect("legacy hook should still produce a snapshot");
    assert_eq!(snapshot.get("call_count").and_then(|v| v.as_u64()), Some(2));
    let received: Vec<String> = snapshot
        .get("lines")
        .and_then(|v| v.as_array())
        .expect("lines should be exported as an array")
        .iter()
        .map(|v| v.as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(received, lines);
}

#[test]
fn run_stream_batch_with_empty_batch_does_not_invoke_handler() {
    let mut ctx = BackendScriptContext::new("@test/stream-empty");
    ctx.load_script(
        "state = { calls = 0 }\n\
         function start() end\n\
         function on_stream_batch(self, program, lines)\n\
           state = { calls = state.calls + 1 }\n\
         end",
    )
    .unwrap();
    ctx.call_init().unwrap();

    let snapshot = ctx.run_stream_batch("pw-mon", &[]).unwrap();
    assert!(
        snapshot.is_none(),
        "empty batch should short-circuit before snapshot"
    );
}

#[test]
fn run_stream_batch_without_any_hook_is_a_noop() {
    let mut ctx = BackendScriptContext::new("@test/stream-no-hook");
    ctx.load_script(
        "state = { value = 0 }\n\
         function start() end",
    )
    .unwrap();
    ctx.call_init().unwrap();

    let snapshot = ctx
        .run_stream_batch("pw-mon", &["changed:".to_string()])
        .unwrap();
    assert!(
        snapshot.is_none(),
        "missing batch and line hooks should produce no snapshot"
    );
}

#[tokio::test]
async fn typed_stream_events_expose_handle_identity_and_exit_status() {
    let mut ctx = BackendScriptContext::new_with_capabilities(
        "@test/typed-stream",
        ["exec.argv:sh:[\"-c\",\"printf 'hello\\\\n'\"]".to_string()],
    );
    ctx.load_script(
        "state = {}\n\
         function start()\n\
           local stream = mesh.exec_stream(\"sh\", { \"-c\", \"printf 'hello\\\\n'\" })\n\
           state = { id = stream.id, generation = stream.generation, program = stream.program }\n\
         end\n\
         function on_stream_event(self, event)\n\
           state = { event = event.type, id = event.stream.id, status = event.stream.status, line = event.line }\n\
         end",
    )
    .unwrap();
    let initial = ctx.call_init().unwrap().unwrap();
    let stream_id = initial.get("id").and_then(|value| value.as_u64()).unwrap();
    assert_eq!(
        initial.get("program").and_then(|value| value.as_str()),
        Some("sh")
    );
    assert!(
        initial
            .get("generation")
            .and_then(|value| value.as_u64())
            .unwrap_or_default()
            > 0
    );

    let streams = ctx.stream_state();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    let mut exited = false;
    while tokio::time::Instant::now() < deadline && !exited {
        streams.wait_for_event().await;
        for event in streams.drain_events() {
            let snapshot = ctx.run_stream_event(&event).unwrap();
            assert_eq!(event.stream.id().raw(), stream_id);
            if matches!(event.kind, StreamEventKind::Exited(_)) {
                let snapshot = snapshot.expect("exit callback should publish state");
                assert_eq!(
                    snapshot.get("event").and_then(|value| value.as_str()),
                    Some("exited")
                );
                assert_eq!(
                    snapshot.get("id").and_then(|value| value.as_u64()),
                    Some(stream_id)
                );
                exited = true;
            }
        }
    }
    assert!(exited, "typed stream exit event should arrive");
    ctx.shutdown_streams().await;
}

/// `(ppid, starttime)` of a live process, or `None` once it is gone.
fn helper_process(pid: i32) -> Option<(i32, u64)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let fields: Vec<&str> = stat[stat.rfind(')')? + 2..].split(' ').collect();
    (fields[0] != "Z").then(|| (fields[1].parse().unwrap(), fields[19].parse().unwrap()))
}

/// Pids and start times of children of `parent` whose argv is exactly `argv`.
fn helper_children(parent: u32, argv: &[&str]) -> Vec<(i32, u64)> {
    let wanted = argv.iter().fold(Vec::new(), |mut cmdline, arg| {
        cmdline.extend_from_slice(arg.as_bytes());
        cmdline.push(0);
        cmdline
    });
    std::fs::read_dir("/proc")
        .unwrap()
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse::<i32>().ok())
        .filter_map(|pid| {
            let (ppid, started) = helper_process(pid)?;
            let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
            (ppid == parent as i32 && cmdline == wanted).then_some((pid, started))
        })
        .collect()
}

fn helper_alive(pid: i32, started: u64) -> bool {
    helper_process(pid).is_some_and(|(_, current)| current == started)
}

fn sleep_stream_context(seconds: &str) -> BackendScriptContext {
    let mut ctx = BackendScriptContext::new_with_capabilities(
        "@test/helper-lifetime",
        [format!("exec.argv:sleep:[\"{seconds}\"]")],
    );
    ctx.load_script(&format!(
        "state = {{}}\nfunction start()\n  mesh.exec_stream(\"sleep\", {{ \"{seconds}\" }})\nend"
    ))
    .unwrap();
    ctx.call_init().unwrap();
    ctx
}

#[tokio::test(flavor = "multi_thread")]
async fn stream_helpers_stop_on_provider_shutdown() {
    let ctx = sleep_stream_context("997");
    let helpers = helper_children(std::process::id(), &["sleep", "997"]);
    assert_eq!(helpers.len(), 1, "one helper should be running");
    ctx.shutdown_streams().await;
    let (pid, started) = helpers[0];
    assert!(!helper_alive(pid, started), "shutdown must reap the helper");
}

/// The shell side of `stream_helpers_die_with_a_killed_shell`: starts one
/// helper through Luau and one from a thread that then exits, and waits to be
/// killed.
async fn helper_lifetime_child() {
    let ctx = sleep_stream_context("1000");
    let streams = ctx.stream_state();
    let runtime = tokio::runtime::Handle::current();
    std::thread::spawn(move || {
        let _runtime = runtime.enter();
        exec_stream::spawn_stream_with_launch_program(
            &streams,
            "sleep".into(),
            vec!["1000".into()],
            "sleep".into(),
            "sleep".into(),
            &exec::ExecLocale::Neutral,
        )
        .unwrap();
    })
    .join()
    .unwrap();
    // A single test's name is printed first, without a line break.
    println!("\nhelper-lifetime-ready");
    std::thread::sleep(std::time::Duration::from_secs(600));
    drop(ctx);
}

#[tokio::test(flavor = "multi_thread")]
async fn stream_helpers_die_with_a_killed_shell() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    if std::env::var_os("MESH_PRIVATE_HELPER_LIFETIME_CHILD").is_some() {
        return helper_lifetime_child().await;
    }
    let mut shell = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "backend::tests::stream_helpers_die_with_a_killed_shell",
            "--nocapture",
        ])
        .env("MESH_PRIVATE_HELPER_LIFETIME_CHILD", "1")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let ready = BufReader::new(shell.stdout.take().unwrap())
        .lines()
        .any(|line| line.is_ok_and(|line| line == "helper-lifetime-ready"));
    let helpers = helper_children(shell.id(), &["sleep", "1000"]);
    let cleanup = |helpers: &[(i32, u64)]| {
        for &(pid, started) in helpers {
            if helper_alive(pid, started) {
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
    };
    if !ready || helpers.len() != 2 {
        let _ = shell.kill();
        let _ = shell.wait();
        cleanup(&helpers);
        panic!("expected two helpers once ready, found {helpers:?} (ready: {ready})");
    }

    // The helper whose spawning thread exited must still be running.
    std::thread::sleep(Duration::from_millis(300));
    let survived = helpers
        .iter()
        .all(|&(pid, started)| helper_alive(pid, started));

    let killed = Instant::now();
    shell.kill().unwrap();
    shell.wait().unwrap();
    let deadline = killed + Duration::from_secs(2);
    while Instant::now() < deadline
        && helpers
            .iter()
            .any(|&(pid, started)| helper_alive(pid, started))
    {
        std::thread::sleep(Duration::from_millis(5));
    }
    let remaining: Vec<_> = helpers
        .iter()
        .copied()
        .filter(|&(pid, started)| helper_alive(pid, started))
        .collect();
    cleanup(&remaining);
    assert!(survived, "a helper died with the thread that spawned it");
    assert!(
        remaining.is_empty(),
        "helpers {remaining:?} outlived the killed shell"
    );
    eprintln!("helpers gone {:?} after SIGKILL", killed.elapsed());
}

#[test]
fn backend_tasks_resume_without_poll_and_isolate_failures() {
    let mut ctx = BackendScriptContext::new("@test/backend-tasks");
    ctx.load_script(
        r#"
state = { value = 0 }
function start(self)
    task.spawn(function()
        task.sleep(0)
        state.value = 7
    end)
    task.delay(0, function() error("independent task failure") end)
    task.delay(0, function() state.ready = true end)
end
"#,
    )
    .unwrap();
    ctx.call_init().unwrap();
    assert_eq!(ctx.pending_task_count(), 3);
    let BackendTaskRun {
        state: payload,
        errors,
        ..
    } = ctx.run_due_tasks(std::time::Instant::now());
    assert_eq!(errors.len(), 1);
    assert!(errors[0].to_string().contains("independent task failure"));
    assert_eq!(
        payload.unwrap(),
        serde_json::json!({"value": 7, "ready": true})
    );
    assert_eq!(ctx.pending_task_count(), 0);
    assert!(ctx.next_task_deadline().is_none());
}

#[test]
fn backend_task_handles_cancel_and_stop_clears_pending_work() {
    let mut ctx = BackendScriptContext::new("@test/backend-task-lifetime");
    ctx.load_script(
        r#"
state = { value = 0 }
function start(self)
    local handle = task.delay(0, function() state.value = 1 end)
    state.cancelled = handle:cancel()
    task.spawn(function() task.sleep(10000); state.value = 2 end)
end
"#,
    )
    .unwrap();
    let state = ctx.call_init().unwrap().unwrap();
    assert_eq!(state["cancelled"], true);
    assert_eq!(ctx.pending_task_count(), 1);
    ctx.call_stop().unwrap();
    assert_eq!(ctx.pending_task_count(), 0);
    assert!(ctx.next_task_deadline().is_none());
}

#[test]
fn backend_task_registration_requires_startup() {
    for source in [
        "task.spawn(function() end); function start(self) end",
        "task.delay(0, function() end); function start(self) end",
        "task.job(function() end); function start(self) end",
    ] {
        let mut ctx = BackendScriptContext::new("@test/backend-task-staging");
        assert!(
            ctx.load_script(source)
                .unwrap_err()
                .to_string()
                .contains("before start(self)")
        );
        assert_eq!(ctx.pending_task_count(), 0);
    }
}

fn synchronous_exec_from_sort_returns_its_result() {
    let mut ctx = BackendScriptContext::new_with_capabilities(
        "@test/sync-exec-sort",
        ["exec.argv:printf:[\"*\"]".into()],
    );
    ctx.load_script(
        r#"
state = {}
function start(self)
    table.sort({2, 1}, function(a, b)
        local result = mesh.exec("printf", {"done"})
        state.success = result.success
        state.output = result.stdout
        return a < b
    end)
end
"#,
    )
    .unwrap();
    let state = ctx.call_init().unwrap().unwrap();
    assert_eq!(state["success"], true);
    assert_eq!(state["output"], "done");
}

#[test]
fn synchronous_exec_without_tokio_returns_its_result() {
    synchronous_exec_from_sort_returns_its_result();
}

#[tokio::test]
async fn synchronous_exec_on_current_thread_runtime_returns_its_result() {
    synchronous_exec_from_sort_returns_its_result();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn synchronous_exec_releases_the_tokio_worker() {
    let root = temp_storage_root("sync-exec-worker");
    std::fs::create_dir_all(&root).unwrap();
    let release = root.join("release");
    let ready = std::sync::Arc::new(tokio::sync::Notify::new());
    let release_ready = ready.clone();
    let release_path = release.clone();
    let independent = tokio::spawn(async move {
        release_ready.notified().await;
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        std::fs::write(release_path, "ready").unwrap();
    });
    let backend = tokio::spawn(async move {
        let mut ctx = BackendScriptContext::new_with_settings_and_capabilities(
            "@test/sync-exec-worker",
            serde_json::json!({"release": release}),
            mesh_core_capability::CapabilitySet::from_ids(["exec.command"]),
        );
        ctx.load_script(r#"
state = {}
function start(self)
    table.sort({2, 1}, function(a, b)
        local result = mesh.exec("sh", {"-c", 'while [ ! -e "$1" ]; do sleep 0.01; done; printf done', "mesh-test", mesh.config().release})
        state.success = result.success
        state.output = result.stdout
        state.error = result.stderr
        return a < b
    end)
end
"#).unwrap();
        ready.notify_one();
        ctx.call_init().unwrap().unwrap()
    });
    let state = backend.await.unwrap();
    independent.await.unwrap();
    let _ = std::fs::remove_dir_all(root);
    assert_eq!(state["success"], true, "{state:?}");
    assert_eq!(state["output"], "done");
}

#[tokio::test]
async fn backend_exec_task_yields_while_independent_tasks_run() {
    let root = temp_storage_root("async-exec");
    std::fs::create_dir_all(&root).unwrap();
    let release = root.join("release");
    let mut ctx = BackendScriptContext::new_with_settings_and_capabilities(
        "@test/async-exec",
        serde_json::json!({"release": release}),
        mesh_core_capability::CapabilitySet::from_ids(["exec.command"]),
    );
    ctx.load_script(r#"
state = { done = false }
function start(self)
    task.spawn(function()
        local result = mesh.exec("sh", {"-c", 'while [ ! -e "$1" ]; do sleep 0.01; done; printf done', "mesh-test", mesh.config().release})
        state.done = result.success
        state.output = result.stdout
        state.error = result.stderr
    end)
    task.delay(0, function() state.independent = true end)
end
"#).unwrap();
    ctx.call_init().unwrap();
    assert_eq!(ctx.pending_task_count(), 2);
    let BackendTaskRun { state, errors, .. } = ctx.run_due_tasks(std::time::Instant::now());
    assert!(errors.is_empty(), "{errors:?}");
    let state = state.unwrap();
    assert_eq!(state["independent"], true);
    assert_eq!(state["done"], false);
    std::fs::write(&release, "ready").unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(3),
        ctx.task_wakeup().notified(),
    )
    .await
    .unwrap();
    let BackendTaskRun { state, errors, .. } = ctx.run_due_tasks(std::time::Instant::now());
    assert!(errors.is_empty(), "{errors:?}");
    let state = state.unwrap();
    assert_eq!(state["done"], true, "{state:?}");
    assert_eq!(state["output"], "done");
    assert_eq!(ctx.pending_task_count(), 0);
    drop(ctx);
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn backend_socket_task_yields_until_the_peer_replies() {
    use std::io::{Read, Write};
    let root = temp_storage_root("async-socket");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("service.sock");
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let (release, released) = std::sync::mpsc::channel();
    let peer = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut request = String::new();
        socket.read_to_string(&mut request).unwrap();
        assert_eq!(request, "request");
        released.recv().unwrap();
        socket.write_all(b"reply").unwrap();
    });
    let mut ctx = BackendScriptContext::new_with_settings_and_capabilities(
        "@test/async-socket",
        serde_json::json!({"socket": path}),
        mesh_core_capability::CapabilitySet::from_ids(["net.socket"]),
    );
    ctx.load_script(
        r#"
state = { done = false }
function start(self)
    task.spawn(function()
        local reply = mesh.socket_request(mesh.config().socket, "request")
        state.done = reply.success
        state.response = reply.response
    end)
    task.delay(0, function() state.independent = true end)
end
"#,
    )
    .unwrap();
    ctx.call_init().unwrap();
    assert_eq!(ctx.pending_task_count(), 2);
    let BackendTaskRun { state, errors, .. } = ctx.run_due_tasks(std::time::Instant::now());
    assert!(errors.is_empty(), "{errors:?}");
    let state = state.unwrap();
    assert_eq!(state["independent"], true);
    assert_eq!(state["done"], false);
    release.send(()).unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(3),
        ctx.task_wakeup().notified(),
    )
    .await
    .unwrap();
    let BackendTaskRun { state, errors, .. } = ctx.run_due_tasks(std::time::Instant::now());
    assert!(errors.is_empty(), "{errors:?}");
    let state = state.unwrap();
    assert_eq!(state["done"], true, "{state:?}");
    assert_eq!(state["response"], "reply");
    peer.join().unwrap();
    drop(ctx);
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn backend_file_task_reads_regular_files_with_an_explicit_grant() {
    let root = temp_storage_root("async-file");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("contents");
    std::fs::write(&path, "hello from a file").unwrap();
    let mut ctx = BackendScriptContext::new_with_settings_and_capabilities(
        "@test/async-file",
        serde_json::json!({"path": path}),
        mesh_core_capability::CapabilitySet::from_ids([format!("fs.read:{}", path.display())]),
    );
    ctx.load_script(
        r#"
state = {}
function start(self)
    task.spawn(function()
        local reply = mesh.read_file(mesh.config().path)
        state.done = reply.success
        state.contents = reply.contents
    end)
end
"#,
    )
    .unwrap();
    let initial = ctx.call_init().unwrap();
    let state = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        // A fast worker can finish task.spawn before start returns.
        if let Some(state) = initial
            && state["done"] == true
        {
            return state;
        }
        loop {
            let BackendTaskRun { state, errors, .. } = ctx.run_due_tasks(std::time::Instant::now());
            assert!(errors.is_empty(), "{errors:?}");
            if let Some(state) = state {
                assert_eq!(state["done"], true);
                return state;
            }
            ctx.task_wakeup().notified().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(state["contents"], "hello from a file");
    drop(ctx);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn backend_file_reads_require_a_grant_and_an_absolute_regular_path() {
    let mut denied = BackendScriptContext::new("@test/denied-file");
    denied
        .load_script("function start(self) mesh.read_file('/etc/passwd') end")
        .unwrap();
    assert!(
        denied
            .call_init()
            .unwrap_err()
            .to_string()
            .contains("fs.read")
    );
    let mut granted =
        BackendScriptContext::new_with_capabilities("@test/file-path", ["fs.read:/**".into()]);
    granted
        .load_script("function start(self) mesh.read_file('relative') end")
        .unwrap();
    assert!(
        granted
            .call_init()
            .unwrap_err()
            .to_string()
            .contains("absolute path")
    );
}

#[test]
fn denied_exec_inside_a_task_preserves_the_reply_contract() {
    let mut ctx = BackendScriptContext::new("@test/denied-async-exec");
    ctx.load_script(
        r#"
state = {}
function start(self)
    task.spawn(function()
        local result = mesh.exec("sh", {"-c", "printf forbidden"})
        state.success = result.success
        state.no_code = result.code == nil
        state.error = result.stderr
    end)
end
"#,
    )
    .unwrap();
    let state = ctx.call_init().unwrap().unwrap();
    assert_eq!(state["success"], false);
    assert_eq!(state["no_code"], true);
    assert!(
        state["error"]
            .as_str()
            .unwrap()
            .contains("denied mesh.exec")
    );
    assert_eq!(ctx.pending_task_count(), 0);
}

trait FinishedCommand {
    /// The state a finished command left, or its handler error.
    fn run_command(
        &mut self,
        command: &str,
        payload: &serde_json::Value,
    ) -> Result<Option<serde_json::Value>, BackendScriptError>;

    fn run_command_finished(
        &mut self,
        command: &str,
        payload: &serde_json::Value,
    ) -> Result<BackendCommandOutcome, BackendScriptError>;
}

impl FinishedCommand for BackendScriptContext {
    fn run_command(
        &mut self,
        command: &str,
        payload: &serde_json::Value,
    ) -> Result<Option<serde_json::Value>, BackendScriptError> {
        let outcome = self.run_command_finished(command, payload)?;
        match outcome.error {
            Some(message) => Err(BackendScriptError::Runtime {
                module_id: "@test/backend".to_string(),
                message,
            }),
            None => Ok(outcome.state.map(super::BackendState::into_payload)),
        }
    }

    fn run_command_finished(
        &mut self,
        command: &str,
        payload: &serde_json::Value,
    ) -> Result<BackendCommandOutcome, BackendScriptError> {
        match self.run_command_with_result(command, payload)? {
            BackendCommandRun::Finished(outcome) => Ok(outcome),
            BackendCommandRun::Suspended { task, .. } => {
                panic!("command {command} suspended as task {task}")
            }
        }
    }
}

const ASYNC_CALLBACKS: &str = r#"
state = { started = false, polls = 0 }
local function wait_for(path)
    return mesh.exec("sh", {"-c", 'while [ ! -e "$1" ]; do sleep 0.01; done; printf ok', "mesh-test", path})
end
function start(self)
    state.started = wait_for(mesh.config().start).stdout == "ok"
end
function on_poll(self)
    state.polls += 1
    state.polled = wait_for(mesh.config().poll).stdout
end
function on_command_fetch(self)
    local amount = mesh.service.payload().amount
    local result = wait_for(mesh.config().command)
    return { ok = result.success, amount = amount }
end
function on_command_fail(self)
    wait_for(mesh.config().command)
    error("failed after suspending")
end
"#;

fn async_callbacks_context(root: &std::path::Path) -> BackendScriptContext {
    std::fs::create_dir_all(root).unwrap();
    let mut ctx = BackendScriptContext::new_with_settings_and_capabilities(
        "@test/async-callbacks",
        serde_json::json!({
            "start": root.join("start"),
            "poll": root.join("poll"),
            "command": root.join("command"),
        }),
        mesh_core_capability::CapabilitySet::from_ids(["exec.command"]),
    );
    ctx.load_script(ASYNC_CALLBACKS).unwrap();
    ctx
}

async fn settle(ctx: &mut BackendScriptContext) -> BackendTaskRun {
    tokio::time::timeout(
        std::time::Duration::from_secs(3),
        ctx.task_wakeup().notified(),
    )
    .await
    .expect("host operation should complete");
    ctx.run_due_tasks(std::time::Instant::now())
}

#[tokio::test]
async fn suspended_start_finishes_before_the_session_runs() {
    let root = temp_storage_root("async-start");
    let mut ctx = async_callbacks_context(&root);
    ctx.call_init().unwrap();
    assert!(ctx.start_pending());
    assert_ne!(
        ctx.session().lifecycle().state(),
        RuntimeLifecycleState::Running
    );
    std::fs::write(root.join("start"), "").unwrap();
    let run = settle(&mut ctx).await;
    assert!(matches!(run.start, Some(Ok(()))), "{run:?}");
    assert!(!ctx.start_pending());
    assert_eq!(
        ctx.session().lifecycle().state(),
        RuntimeLifecycleState::Running
    );
    assert_eq!(run.state.unwrap()["started"], true);
    drop(ctx);
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn suspended_poll_stays_in_flight_until_its_host_call_returns() {
    let root = temp_storage_root("async-poll");
    let mut ctx = async_callbacks_context(&root);
    std::fs::write(root.join("start"), "").unwrap();
    ctx.call_init().unwrap();
    let _ = settle(&mut ctx).await;
    assert!(ctx.run_poll().unwrap().is_none());
    assert!(ctx.poll_in_flight());
    std::fs::write(root.join("poll"), "").unwrap();
    let run = settle(&mut ctx).await;
    assert_eq!(run.polls.len(), 1);
    assert!(run.polls[0].is_ok());
    assert!(!ctx.poll_in_flight());
    assert_eq!(run.state.unwrap()["polled"], "ok");
    drop(ctx);
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn suspended_command_settles_with_its_own_payload_and_result() {
    let root = temp_storage_root("async-command");
    let mut ctx = async_callbacks_context(&root);
    std::fs::write(root.join("start"), "").unwrap();
    ctx.call_init().unwrap();
    let _ = settle(&mut ctx).await;
    let BackendCommandRun::Suspended { task: fetch, .. } = ctx
        .run_command_with_result("fetch", &serde_json::json!({ "amount": 3 }))
        .unwrap()
    else {
        panic!("fetch should suspend on mesh.exec");
    };
    let BackendCommandRun::Suspended { task: fail, .. } = ctx
        .run_command_with_result("fail", &serde_json::json!({}))
        .unwrap()
    else {
        panic!("fail should suspend on mesh.exec");
    };
    std::fs::write(root.join("command"), "").unwrap();
    let mut settled = HashMap::new();
    while settled.len() < 2 {
        for (task, outcome) in settle(&mut ctx).await.commands {
            settled.insert(task, outcome.unwrap());
        }
    }
    assert_eq!(
        settled[&fetch].result,
        serde_json::json!({ "ok": true, "amount": 3 })
    );
    assert!(
        settled[&fail]
            .error
            .as_deref()
            .is_some_and(|error| error.contains("failed after suspending"))
    );
    assert_eq!(settled[&fail].result["ok"], false);
    drop(ctx);
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn cancelling_a_suspended_command_drops_its_task() {
    let root = temp_storage_root("async-cancel");
    let mut ctx = async_callbacks_context(&root);
    std::fs::write(root.join("start"), "").unwrap();
    ctx.call_init().unwrap();
    let _ = settle(&mut ctx).await;
    let BackendCommandRun::Suspended { task, .. } = ctx
        .run_command_with_result("fetch", &serde_json::json!({ "amount": 1 }))
        .unwrap()
    else {
        panic!("fetch should suspend on mesh.exec");
    };
    assert!(ctx.cancel_task(task));
    assert_eq!(ctx.pending_task_count(), 0);
    std::fs::write(root.join("command"), "").unwrap();
    let run = settle(&mut ctx).await;
    assert!(run.commands.is_empty());
    drop(ctx);
    let _ = std::fs::remove_dir_all(root);
}

/// Run `on_poll` and, when it suspends on a host operation, wait for it to
/// finish. Returns the state snapshot after the poll.
fn settled_poll(ctx: &mut BackendScriptContext) -> serde_json::Value {
    let mut state = ctx.run_poll().unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while ctx.poll_in_flight() {
        assert!(std::time::Instant::now() < deadline, "poll did not settle");
        std::thread::sleep(std::time::Duration::from_millis(2));
        let run = ctx.run_due_tasks(std::time::Instant::now());
        for poll in run.polls {
            poll.unwrap();
        }
        state = run.state.or(state);
    }
    state.unwrap().into_payload()
}

fn settled_command(
    ctx: &mut BackendScriptContext,
    command: &str,
    payload: &serde_json::Value,
) -> BackendCommandOutcome {
    if let BackendCommandRun::Finished(outcome) =
        ctx.run_command_with_result(command, payload).unwrap()
    {
        return outcome;
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        assert!(std::time::Instant::now() < deadline, "{command} did not settle");
        std::thread::sleep(std::time::Duration::from_millis(2));
        let run = ctx.run_due_tasks(std::time::Instant::now());
        if let Some((_, outcome)) = run.commands.into_iter().next() {
            return outcome.unwrap();
        }
    }
}

#[test]
fn hyprland_focuses_named_workspaces_by_name_with_lua_quoting() {
    let script = bundled_backend_script("../../../../modules/backend/hyprland-wm/src/main.luau");
    let mut context = BackendScriptContext::new("@mesh/hyprland-wm");
    context.load_script(&script).unwrap();
    context
        .ensure_lua()
        .unwrap()
        .load(
            r#"
state.workspaces = { { id = -1337, name = 'notes "quoted"' } }
exec_calls = {}
mesh.exec = function(program, args)
    exec_calls[#exec_calls + 1] = args
    return { success = true, stdout = "", stderr = "" }
end
"#,
        )
        .exec()
        .unwrap();
    context
        .run_command_finished("focus_workspace", &serde_json::json!({"id":-1337}))
        .unwrap();
    let lua = context.ensure_lua().unwrap();
    let calls: Table = lua.globals().get("exec_calls").unwrap();
    assert_eq!(calls.raw_len(), 1);
    let args: Table = calls.get(1).unwrap();
    let dispatcher: String = args.get(2).unwrap();
    let captured = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let captured_clone = captured.clone();
    let focus = lua
        .create_function(move |_, args: Table| {
            *captured_clone.lock().unwrap() = args.get::<String>("workspace")?;
            Ok(())
        })
        .unwrap();
    let dsp = lua.create_table().unwrap();
    dsp.set("focus", focus).unwrap();
    let hl = lua.create_table().unwrap();
    hl.set("dsp", dsp).unwrap();
    let env = lua.create_table().unwrap();
    env.set("hl", hl).unwrap();
    lua.load(&dispatcher).set_environment(env).exec().unwrap();
    assert_eq!(*captured.lock().unwrap(), "name:notes \"quoted\"");
}

#[test]
fn hyprland_workspace_snapshot_preserves_named_ids_and_output_metadata() {
    let script = bundled_backend_script("../../../../modules/backend/hyprland-wm/src/main.luau");
    let mut context = BackendScriptContext::new("@mesh/hyprland-wm");
    context.load_script(&script).unwrap();
    context.ensure_lua().unwrap().load(r#"
mesh.socket_stream = function(_path) return { program = "socket" } end
mesh.socket_request = function(_path, request)
    if request == "j/activeworkspace" then return { success = true, response = '{"id":-1337}' } end
    if request == "j/activewindow" then return { success = true, response = '{}' } end
    if request == "j/workspaces" then return { success = true, response = [=[[{"id":-1337,"name":"code \"quoted\" {pane}","windows":1,"lastwindow":{"title":"{nested}"},"monitor":"DP-1"},{"id":2,"name":"2","windows":0,"monitor":"DP-2"},{"id":-99,"name":"special:chat","windows":1}]]=] } end
    return { success = false }
end
mesh.exec = function(program, args)
    if program == "sh" and string.find(args[2], "HYPRLAND_INSTANCE_SIGNATURE", 1, true) then
        return { success = true, stdout = "test-instance" }
    end
    if program == "sh" then return { success = true, stdout = "/run/user/1000" } end
    return { success = false }
end
"#).exec().unwrap();
    context.call_init().unwrap();
    let state = settled_poll(&mut context);
    assert_eq!(state["active_workspace"], serde_json::json!(-1337));
    let workspaces = state["workspaces"].as_array().unwrap();
    assert_eq!(workspaces.len(), 2);
    assert_eq!(
        workspaces[0]["name"],
        serde_json::json!("code \"quoted\" {pane}")
    );
    assert_eq!(workspaces[0]["output"], serde_json::json!("DP-1"));
    assert_eq!(workspaces[0]["focused"], serde_json::json!(true));
    assert!(
        workspaces[0]
            .get("index")
            .is_none_or(serde_json::Value::is_null)
    );
    assert_eq!(workspaces[1]["index"], serde_json::json!(2));
    assert_eq!(workspaces[1]["focused"], serde_json::json!(false));
}

#[test]
fn failed_command_preserves_table_identity_without_publishing() {
    let mut ctx = BackendScriptContext::new("@test/command-publication");
    ctx.load_script(
        r#"
state = { value = 0 }
local captured = state
function start(self) end
function on_command_fail(self)
    state.value = 1
    mesh.service.emit({ value = 99 })
    error("failed")
end
function on_command_check(self)
    assert(state == captured)
    state.value += 1
    return { ok = true }
end
"#,
    )
    .unwrap();
    assert_eq!(ctx.call_init().unwrap().unwrap()["value"], 0);
    let failed = ctx
        .run_command_finished("fail", &serde_json::json!({}))
        .unwrap();
    assert!(failed.error.is_some());
    assert!(failed.state.is_none());
    let success = ctx
        .run_command_finished("check", &serde_json::json!({}))
        .unwrap();
    assert_eq!(success.state.unwrap()["value"], 2);
}

#[test]
fn task_publication_keeps_the_last_success_before_a_failure() {
    let mut ctx = BackendScriptContext::new("@test/task-publication");
    ctx.load_script(
        r#"
state = { value = 0 }
function start(self)
    task.delay(0, function() state.value = 1 end)
    task.delay(0, function()
        state.value = 2
        mesh.service.emit({ value = 99 })
        error("failed task")
    end)
end
"#,
    )
    .unwrap();
    ctx.call_init().unwrap();
    let run = ctx.run_due_tasks(std::time::Instant::now());
    assert_eq!(run.errors.len(), 1);
    assert_eq!(run.state.unwrap()["value"], 1);
    let run = ctx.run_due_tasks(std::time::Instant::now());
    assert!(run.state.is_none());
}

#[test]
fn suspended_command_failure_does_not_publish_partial_state() {
    let mut ctx = BackendScriptContext::new("@test/suspended-publication");
    ctx.load_script(
        r#"
state = { value = 0 }
function start(self) end
function on_command_fail(self)
    state.value = 1
    mesh.service.emit({ value = 99 })
    task.sleep(0)
    state.value = 2
    error("failed after yield")
end
"#,
    )
    .unwrap();
    ctx.call_init().unwrap();
    let run = ctx
        .run_command_with_result("fail", &serde_json::json!({}))
        .unwrap();
    assert!(matches!(
        run,
        BackendCommandRun::Suspended { state: None, .. }
    ));
    let run = ctx.run_due_tasks(std::time::Instant::now());
    assert!(run.state.is_none());
    assert_eq!(run.commands.len(), 1);
    assert!(run.commands[0].1.as_ref().unwrap().error.is_some());
}

#[test]
fn native_event_sources_require_grants_and_startup() {
    let calls = [
        "mesh.dbus_subscribe('session', { sender = 'org.mesh.Test', path_namespace = '/org/mesh/Test' })",
        "mesh.dbus_subscribe('system', { sender = 'org.mesh.Test', path_namespace = '/org/mesh/Test' })",
        "mesh.pipewire_subscribe()",
        "mesh.netlink_subscribe({'link'})",
        "mesh.wayland_subscribe('foreign-toplevel')",
        "mesh.wayland_inhibit_idle(true)",
        "mesh.wayland_resume_idle_inhibition()",
    ];
    for call in calls {
        let mut ctx = BackendScriptContext::new("@test/native-denied");
        ctx.load_script(&format!(
            "state = {{}}; function start(self) state.denied = ({call}) == false end"
        ))
        .unwrap();
        assert_eq!(ctx.call_init().unwrap().unwrap()["denied"], true);
        assert_eq!(ctx.stream_state().active_stream_count(), 0);
        let mut ctx = BackendScriptContext::new("@test/native-staging");
        assert!(
            ctx.load_script(&format!("{call}; function start(self) end"))
                .unwrap_err()
                .to_string()
                .contains("before start(self)")
        );
    }
}

#[test]
fn dbus_call_requires_a_matching_grant_and_startup() {
    let call = "mesh.dbus_call('session', { destination = 'org.mesh.Test', path = '/org/mesh/Test', interface = 'org.mesh.Test', member = 'Echo' })";
    for grants in [
        vec![],
        vec!["dbus.subscribe:session:org.mesh.Test".to_string()],
        vec!["dbus.read:session:org.mesh.Test:org.mesh.Test".to_string()],
        vec!["dbus.call:system:*:org.mesh.Test".to_string()],
        vec!["dbus.call:session:org.mesh.Other:org.mesh.Test".to_string()],
        vec!["dbus.call:session:*:org.mesh.Other".to_string()],
    ] {
        let mut ctx =
            BackendScriptContext::new_with_capabilities("@test/dbus-call", grants.clone());
        ctx.load_script(&format!(
            "state = {{}}; function start(self) local reply = {call}; state.success = reply.success; state.error = reply.error end"
        ))
        .unwrap();
        let state = ctx.call_init().unwrap().unwrap();
        assert_eq!(state["success"], false, "{grants:?}");
        assert_eq!(
            state["error"], "missing capability dbus.call:session:org.mesh.Test:org.mesh.Test",
            "{grants:?}"
        );
    }
    let mut ctx = BackendScriptContext::new("@test/dbus-call-staging");
    assert!(
        ctx.load_script(&format!("{call}; function start(self) end"))
            .unwrap_err()
            .to_string()
            .contains("before start(self)")
    );
    let mut ctx = BackendScriptContext::new("@test/dbus-call-fields");
    ctx.load_script("function start(self) mesh.dbus_call('session', { destination = 'a.b', path = '/', interface = 'a.b', member = 'C', extra = 1 }) end")
        .unwrap();
    assert!(ctx.call_init().is_err());
}

#[test]
fn dbus_serve_requires_an_ownership_grant_for_that_name_and_bus() {
    let serve = "mesh.dbus_serve('session', { name = 'org.mesh.Served', path = '/org/mesh/Served', interface = 'org.mesh.Served' })";
    for grants in [
        vec![],
        vec!["dbus.subscribe:session:org.mesh.Served".to_string()],
        vec!["dbus.call:session:*:org.mesh.Served".to_string()],
        vec!["dbus.own:system:org.mesh.Served".to_string()],
        vec!["dbus.own:session:org.mesh.Other".to_string()],
    ] {
        let mut ctx =
            BackendScriptContext::new_with_capabilities("@test/dbus-serve", grants.clone());
        ctx.load_script(&format!(
            "state = {{}}; function start(self) state.served = {serve} end"
        ))
        .unwrap();
        let state = ctx.call_init().unwrap().unwrap();
        assert_eq!(state["served"], false, "{grants:?}");
    }
    let mut ctx = BackendScriptContext::new("@test/dbus-serve-staging");
    assert!(
        ctx.load_script(&format!("{serve}; function start(self) end"))
            .unwrap_err()
            .to_string()
            .contains("before start(self)")
    );
    let mut ctx = BackendScriptContext::new("@test/dbus-reply-foreign");
    ctx.load_script(
        "state = {}; function start(self) state.replied = mesh.dbus_reply({ id = 1, generation = 999 }, 1, {}) end",
    )
    .unwrap();
    let state = ctx.call_init().unwrap().unwrap();
    assert_eq!(
        state["replied"], false,
        "a handle from another generation is ignored"
    );
}

#[test]
fn stream_callbacks_suspend_and_report_completion_and_failure() {
    for hook in ["on_stream_batch", "on_stream_line"] {
        let mut ctx = BackendScriptContext::new("@test/async-stream");
        ctx.load_script(&format!(
            r#"
state = {{ count = 0 }}
function start(self) mesh.service.set_poll_interval(0) end
function {hook}(self, program, data)
    task.sleep(0)
    state.count += 1
    if program == "fail" then error("stream failed") end
end
"#
        ))
        .unwrap();
        ctx.call_init().unwrap();
        assert_eq!(ctx.poll_interval_ms(), 0);
        assert!(
            ctx.run_stream_batch("test", &["a".into(), "b".into()])
                .unwrap()
                .is_none()
        );
        assert!(ctx.stream_in_flight());
        let mut completed = 0;
        for _ in 0..3 {
            let run = ctx.run_due_tasks(std::time::Instant::now());
            assert!(run.errors.is_empty());
            completed += run.streams.len();
        }
        assert_eq!(completed, 1);
        assert!(!ctx.stream_in_flight());
        ctx.run_stream_batch("fail", &["a".into()]).unwrap();
        let run = ctx.run_due_tasks(std::time::Instant::now());
        assert!(run.state.is_none());
        assert_eq!(run.streams.len(), 1);
        assert!(
            run.streams[0]
                .as_ref()
                .unwrap_err()
                .to_string()
                .contains("stream failed")
        );
    }
}

#[tokio::test]
async fn stop_hook_suspends_cancels_old_tasks_and_runs_once() {
    let mut ctx = BackendScriptContext::new("@test/async-stop");
    ctx.load_script(
        r#"
state = { stopped = 0 }
function start(self) task.delay(0, function() error("old task ran") end) end
function stop(self)
    task.sleep(0)
    state.stopped += 1
end
"#,
    )
    .unwrap();
    ctx.call_init().unwrap();
    ctx.call_stop_async().await.unwrap();
    ctx.call_stop_async().await.unwrap();
    assert_eq!(ctx.pending_task_count(), 0);
    assert_eq!(
        ctx.take_service_state_snapshot().unwrap().unwrap()["stopped"],
        1
    );
}

#[tokio::test]
async fn stop_hook_has_a_bounded_shutdown_deadline() {
    let mut ctx = BackendScriptContext::new("@test/stop-deadline");
    ctx.load_script("function start(self) end; function stop(self) task.sleep(10000) end")
        .unwrap();
    ctx.call_init().unwrap();
    let error = ctx.call_stop_async().await.unwrap_err();
    assert!(error.to_string().contains("shutdown deadline"));
    assert_eq!(ctx.pending_task_count(), 0);
}

#[test]
fn shipped_providers_prefer_native_sources_and_fall_back_when_the_source_closes() {
    for (module, native, program, fallback) in [
        (
            "upower-power",
            "dbus_subscribe",
            "dbus:system:org.freedesktop.UPower",
            0,
        ),
        (
            "networkmanager-network",
            "dbus_subscribe",
            "dbus:system:org.freedesktop.NetworkManager",
            0,
        ),
        ("pipewire-audio", "pipewire_subscribe", "pipewire", 1),
    ] {
        let mut ctx = BackendScriptContext::new(format!("@mesh/{module}"));
        let source = bundled_backend_script(&format!(
            "../../../../modules/backend/{module}/src/main.luau"
        ));
        ctx.load_script(&source).unwrap();
        ctx.ensure_lua()
            .unwrap()
            .load(format!(
                r#"
monitor_count = 0
native_count = 0
mesh.{native} = function(...)
    native_count += 1
    return {{ program = "{program}" }}
end
mesh.service.can_exec = function(...) return true end
mesh.exec_stream = function(program, args)
    monitor_count += 1
    return {{ program = program }}
end
mesh.exec = function(...) return {{ success = true, stdout = "", stderr = "" }} end
"#
            ))
            .exec()
            .unwrap();
        ctx.call_init().unwrap();
        let lua = ctx.ensure_lua().unwrap().clone();
        assert_eq!(
            lua.globals().get::<u32>("native_count").unwrap(),
            1,
            "{module}"
        );
        assert_eq!(
            lua.globals().get::<u32>("monitor_count").unwrap(),
            0,
            "{module}"
        );
        lua.globals()
            .get::<mlua::Function>("on_stream_closed")
            .unwrap()
            .call::<()>((mlua::Value::Nil, program, false))
            .unwrap();
        // UPower and NetworkManager read over D-Bus only; no CLI monitor remains.
        assert_eq!(
            lua.globals().get::<u32>("monitor_count").unwrap(),
            fallback,
            "{module}"
        );
    }
}

#[tokio::test]
#[ignore = "requires live UPower, NetworkManager and PipeWire; reads provider state only"]
async fn live_provider_event_profile() {
    use std::time::{Duration, Instant};
    for native in [false, true] {
        let mut contexts = Vec::new();
        for module in ["upower-power", "networkmanager-network", "pipewire-audio"] {
            let mut ctx = BackendScriptContext::new_with_capabilities(
                format!("@mesh/{module}"),
                [
                    "exec.command",
                    "dbus.subscribe:system:org.freedesktop.UPower",
                    "dbus.subscribe:system:org.freedesktop.NetworkManager",
                    "dbus.read:system:org.freedesktop.UPower:org.freedesktop.UPower.Device",
                    "dbus.read:system:org.freedesktop.NetworkManager:org.freedesktop.NetworkManager",
                    "dbus.read:system:org.freedesktop.NetworkManager:org.freedesktop.NetworkManager.Device",
                    "dbus.read:system:org.freedesktop.NetworkManager:org.freedesktop.NetworkManager.Device.Wireless",
                    "dbus.read:system:org.freedesktop.NetworkManager:org.freedesktop.NetworkManager.AccessPoint",
                    "pipewire.observe",
                ]
                .map(str::to_owned),
            );
            ctx.load_script(&bundled_backend_script(&format!(
                "../../../../modules/backend/{module}/src/main.luau"
            )))
            .unwrap();
            ctx.ensure_lua()
                .unwrap()
                .load(
                    r#"
exec_count = 0
monitor_count = 0
local exec = mesh.exec
mesh.exec = function(...)
    exec_count += 1
    return exec(...)
end
local stream = mesh.exec_stream
mesh.exec_stream = function(...)
    monitor_count += 1
    return stream(...)
end
"#,
                )
                .exec()
                .unwrap();
            if native && module == "networkmanager-network" {
                ctx.ensure_lua().unwrap().load(r#"
signal_counts = {}
local previous = on_stream_line
function on_stream_line(self, program, line)
    if program:sub(1, 5) == "dbus:" then
        local signal = mesh.json.decode(line)
        local keys = {}
        local fields = signal.body or {}
        local changed = fields[2] and fields[2].value
        if type(changed) == "table" then
            for key in pairs(changed) do keys[#keys + 1] = tostring(key) end
            table.sort(keys)
        end
        local label = (signal.interface or "") .. ":" .. (signal.member or "") .. ":" .. table.concat(keys, ",")
        signal_counts[label] = (signal_counts[label] or 0) + 1
    end
    return previous(self, program, line)
end
"#).exec().unwrap();
            }
            if !native {
                ctx.ensure_lua().unwrap().load("mesh.dbus_subscribe = function(...) return false end; mesh.pipewire_subscribe = function(...) return false end").exec().unwrap();
            }
            ctx.call_init().unwrap();
            contexts.push(ctx);
        }
        let mut next_poll = vec![Instant::now(); contexts.len()];
        let mut poll_started = vec![false; contexts.len()];
        let mut intervals = vec![0; contexts.len()];
        let started = Instant::now();
        let mut initial_execs = None;
        let mut maximum_workers = 0;
        while started.elapsed() < Duration::from_secs(5) {
            for (index, ctx) in contexts.iter_mut().enumerate() {
                let run = ctx.run_due_tasks(Instant::now());
                assert!(run.errors.is_empty(), "{:?}", run.errors);
                assert!(run.streams.iter().all(Result::is_ok), "{:?}", run.streams);
                if !ctx.start_pending() && !ctx.stream_in_flight() {
                    let events = ctx.stream_state().drain_dispatch_batch(false);
                    let mut lines = Vec::new();
                    let mut program = String::new();
                    for event in events {
                        match event.kind {
                            StreamEventKind::Line(line) => {
                                program = event.stream.program().into();
                                lines.push(line);
                            }
                            StreamEventKind::Exited(status) => {
                                ctx.run_stream_closed(&event.stream, status.success)
                                    .unwrap();
                            }
                            StreamEventKind::Failed(message) => {
                                panic!("live source failed: {message}")
                            }
                            _ => {}
                        }
                    }
                    if !lines.is_empty() {
                        ctx.run_stream_batch(&program, &lines).unwrap();
                    }
                }
                if poll_started[index] && intervals[index] != ctx.poll_interval_ms() {
                    intervals[index] = ctx.poll_interval_ms();
                    next_poll[index] = Instant::now() + Duration::from_millis(intervals[index]);
                }
                if !ctx.start_pending()
                    && !ctx.poll_in_flight()
                    && Instant::now() >= next_poll[index]
                {
                    ctx.run_poll().unwrap();
                    poll_started[index] = true;
                    intervals[index] = ctx.poll_interval_ms();
                    next_poll[index] = Instant::now() + Duration::from_millis(intervals[index]);
                }
            }
            maximum_workers = maximum_workers.max(super::task_io::active_workers());
            if started.elapsed() >= Duration::from_secs(2) && initial_execs.is_none() {
                initial_execs = Some(
                    contexts
                        .iter_mut()
                        .map(|ctx| {
                            ctx.ensure_lua()
                                .unwrap()
                                .globals()
                                .get::<u64>("exec_count")
                                .unwrap()
                        })
                        .sum::<u64>(),
                );
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        let execs = contexts
            .iter_mut()
            .map(|ctx| {
                ctx.ensure_lua()
                    .unwrap()
                    .globals()
                    .get::<u64>("exec_count")
                    .unwrap()
            })
            .sum::<u64>();
        let monitors = contexts
            .iter_mut()
            .map(|ctx| {
                ctx.ensure_lua()
                    .unwrap()
                    .globals()
                    .get::<u64>("monitor_count")
                    .unwrap()
            })
            .sum::<u64>();
        println!(
            "live_provider_event_profile native={native} providers=3 seconds=5 settled_seconds=3 exec_calls={} monitor_starts={monitors} peak_host_workers={maximum_workers}",
            execs - initial_execs.unwrap()
        );
        if native {
            assert_eq!(monitors, 0);
        }
        if native {
            let lua = contexts[1].ensure_lua().unwrap().clone();
            let counts: std::collections::HashMap<String, u64> =
                mlua::LuaSerdeExt::from_value(&lua, lua.globals().get("signal_counts").unwrap())
                    .unwrap();
            println!("NetworkManager signal counts: {counts:?}");
        }
        for ctx in &mut contexts {
            ctx.call_stop_async().await.unwrap();
            ctx.shutdown_exec();
            ctx.shutdown_streams().await;
        }
    }
}

#[tokio::test]
async fn native_stream_handles_cancel_only_their_own_generation() {
    let root = temp_storage_root("watch-close");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("watched");
    std::fs::write(&path, "initial").unwrap();
    let mut ctx = BackendScriptContext::new_with_settings_and_capabilities(
        "@test/watch-close",
        serde_json::json!({ "path": path }),
        mesh_core_capability::CapabilitySet::from_ids([format!("fs.watch:{}", path.display())]),
    );
    ctx.load_script(
        r#"
state = {}
function start(self)
    local source = mesh.watch_path(mesh.config().path)
    state.foreign = mesh.close_stream({ id = source.id, generation = source.generation + 1 })
    state.closed = mesh.close_stream(source)
    state.again = mesh.close_stream(source)
end
"#,
    )
    .unwrap();
    let state = ctx.call_init().unwrap().unwrap();
    assert_eq!(state["foreign"], false);
    assert_eq!(state["closed"], true);
    assert_eq!(state["again"], false);
    ctx.shutdown_streams().await;
    assert_eq!(ctx.stream_state().active_stream_count(), 0);
    drop(ctx);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn suspended_stream_publications_are_private_until_success_and_discarded_on_failure() {
    for fails in [false, true] {
        let mut ctx = BackendScriptContext::new("@test/stream-publications");
        ctx.load_script(&format!(
            r#"
function start(self) end
function on_stream_batch(self, program, lines)
    self.Changed:fire({{ source = "stream" }})
    mesh.service.emit({{ source = "stream" }})
    task.sleep(0)
    if {fails} then error("stream failure") end
end
function on_command_ping(self)
    self.Changed:fire({{ source = "command" }})
    return {{ ok = true }}
end
"#
        ))
        .unwrap();
        ctx.call_init().unwrap();
        ctx.run_stream_batch("test", &["record".into()]).unwrap();
        assert!(ctx.drain_events().is_empty());
        let outcome = ctx
            .run_command_finished("ping", &serde_json::json!({}))
            .unwrap();
        assert!(outcome.state.is_none());
        let events = ctx.drain_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].payload["source"], "command");
        let run = ctx.run_due_tasks(std::time::Instant::now());
        assert_eq!(run.streams.len(), 1);
        let events = ctx.drain_events();
        if fails {
            assert!(run.streams[0].is_err());
            assert!(run.state.is_none());
            assert!(events.is_empty());
        } else {
            assert!(run.streams[0].is_ok());
            assert_eq!(run.state.unwrap()["source"], "stream");
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].payload["source"], "stream");
        }
    }
}

#[test]
fn suspended_publication_bytes_are_bounded_and_cancelled_tasks_release_them() {
    let mut ctx = BackendScriptContext::new("@test/suspended-output-budget");
    ctx.load_script(
        r#"
local handles = {}
local payload = string.rep("x", 32000)
function start(self) end
function on_command_fill(self)
    for index = 1, 64 do
        handles[index] = task.delay(0, function()
            mesh.service.emit({ value = payload })
            task.sleep(10000)
        end)
    end
    return { ok = true }
end
function on_command_clear(self)
    for _, handle in ipairs(handles) do handle:cancel() end
    handles = {}
    return { ok = true }
end
"#,
    )
    .unwrap();
    ctx.call_init().unwrap();
    for iteration in 0..2 {
        ctx.run_command_finished("fill", &serde_json::json!({}))
            .unwrap();
        let run = ctx.run_due_tasks(std::time::Instant::now());
        assert!(
            !run.errors.is_empty(),
            "suspended snapshots must share the byte budget: iteration={iteration}, pending={}",
            ctx.pending_task_count()
        );
        assert!(ctx.pending_task_count() > 0);
        ctx.run_command_finished("clear", &serde_json::json!({}))
            .unwrap();
        ctx.run_due_tasks(std::time::Instant::now());
        assert_eq!(ctx.pending_task_count(), 0);
    }
}

#[test]
fn wallpaper_listing_survives_a_failed_run_and_clears_for_a_missing_folder() {
    let lua = mlua::Lua::new();
    lua.load(bundled_backend_script(
        "../../../../modules/backend/wallpaper-directory/src/main.luau",
    ))
    .exec()
    .unwrap();
    lua.load(r##"
task = { spawn = function() end }
local demand = false
local calls = 0
mesh = { service = { has_consumers = function() return demand end } }
local listing = { success = true, code = 0, stdout = "/library\0r\t/library/a.png\0" }
local interval
mesh.config = function() return { directory = "/library" } end
mesh.service.set_poll_interval = function(ms) interval = ms end
mesh.exec = function(_, argv)
    calls += 1
    if #argv == 5 then return listing end
    return { success = false }
end
start({})
on_poll({})
assert(calls == 0 and not state.available)
demand = true
on_demand({}, true)
on_poll({})
assert(state.available and #state.wallpapers == 1)
listing = { success = false, code = -1, stdout = "" }
on_poll({})
assert(state.available and #state.wallpapers == 1, "a failed run keeps the listing")
assert(interval == 5000, "and retries soon")
listing = { success = false, code = 1, stdout = "" }
on_poll({})
assert(not state.available and #state.wallpapers == 0, "a missing folder is unavailable")
assert(interval == 60000)
listing = { success = true, stdout = "/library\0r\t/library/a.png\0prism:r\t/theme/ribbon.jpg\0r\t/theme/ribbon.jpg\0" }
on_poll({})
assert(#state.wallpapers == 2)
assert(state.wallpapers[1].name == "Prism Ribbon")
assert(state.wallpapers[1].path == "/theme/ribbon.jpg")
assert(state.wallpapers[2].name == "a")
"##)
    .exec()
    .unwrap();
}

#[test]
fn wallpaper_previews_follow_replacements_and_retry_failed_conversions() {
    let lua = mlua::Lua::new();
    lua.load(bundled_backend_script(
        "../../../../modules/backend/wallpaper-directory/src/main.luau",
    ))
    .exec()
    .unwrap();
    lua.load(r##"
task = {}
mesh = { service = { has_consumers = function() return true end } }
local path = "/library/a\nb.png"
local revision = "a"
local available = true
local works = true
local jobs = 0
local pending
task.spawn = function(fn) pending = fn end
mesh.config = function() return { directory = "/library" } end
mesh.service.set_poll_interval = function() end
mesh.exec = function(_, argv)
    if #argv == 5 then
        local row = available and revision .. "\t" .. path .. "\0" or ""
        return { success = true, stdout = "/library\0" .. row }
    end
    assert(argv[4] == path and argv[5] == revision)
    jobs += 1
    if not works then return { success = false } end
    if argv[6] == "thumbnail" then
        return { success = true, stdout = "thumb-" .. revision .. "\0" .. (revision == "a" and "FF0000" or "0000FF") }
    end
    return { success = true, stdout = "pan-" .. revision }
end
start({})
assert(state.wallpapers[1].thumbnail == path)
on_demand({}, false)
pending()
assert(jobs == 0, "falling demand must stop queued previews")
on_demand({}, true)
on_poll({})
pending()
local function check(rev, color)
    local item = state.wallpapers[1]
    assert(item.thumbnail == "thumb-" .. rev and item.panorama == "pan-" .. rev and item.color == color)
end
check("a", "#ff0000")
on_poll({})
pending()
assert(jobs == 2)
revision = "b"
works = false
on_poll({})
check("a", "#ff0000")
pending()
check("a", "#ff0000")
assert(jobs == 4)
works = true
on_command_refresh({})
pending()
check("b", "#0000ff")
assert(jobs == 6)
available = false
on_poll({})
pending()
assert(#state.wallpapers == 0)
available = true
on_poll({})
assert(state.wallpapers[1].thumbnail == path)
pending()
check("b", "#0000ff")
assert(jobs == 8)
"##).exec().unwrap();
}

#[test]
fn network_provider_prefers_active_access_point_for_duplicate_ssids() {
    let mut ctx = BackendScriptContext::new("@test/network-duplicate-ssid");
    ctx.load_script(&bundled_backend_script(
        "../../../../modules/backend/networkmanager-network/src/main.luau",
    )).unwrap();
    ctx.ensure_lua().unwrap().load(r#"
mesh.dbus_subscribe = function(...) return { program = "dbus:network" } end
local reverse = false
function set_reverse(value) reverse = value end
mesh.dbus_call = function(_, req)
    local data
    if req.path == "/org/freedesktop/NetworkManager" then
        data = { WirelessEnabled = true, Connectivity = 4, Devices = { "/wifi" } }
    elseif req.path == "/wifi" and req.args[1]:find("Wireless") then
        data = { ActiveAccessPoint = "/active", AccessPoints = reverse and { "/active", "/other" } or { "/other", "/active" } }
    elseif req.path == "/wifi" then
        data = { DeviceType = 2, State = 100, Interface = "wlan0" }
    else
        data = { Ssid = { 84, 101, 115, 116 }, Strength = req.path == "/active" and 30 or 90,
            Flags = req.path == "/active" and 1 or 0, WpaFlags = 0, RsnFlags = 0 }
    end
    local entries = {}
    for k, v in pairs(data) do entries[k] = { value = v } end
    return { success = true, body = { { value = entries } } }
end
"#).exec().unwrap();
    ctx.call_init().unwrap();
    for reverse in [false, true] {
        ctx.ensure_lua().unwrap().globals().get::<mlua::Function>("set_reverse").unwrap().call::<()>(reverse).unwrap();
        ctx.run_poll().unwrap();
        let valid: bool = ctx.ensure_lua().unwrap().load(
            "return #state.networks == 1 and state.networks[1].connected and state.networks[1].secured and state.networks[1].signal == 30 and state.signal == 30 and state.ssid == 'Test'"
        ).eval().unwrap();
        assert!(valid);
    }
}

#[test]
fn upower_battery_property_signals_refresh_once_per_batch() {
    let mut ctx = BackendScriptContext::new("@test/power-signals");
    ctx.load_script(&bundled_backend_script(
        "../../../../modules/backend/upower-power/src/main.luau",
    )).unwrap();
    ctx.ensure_lua().unwrap().load(r#"
reads = 0
level = 30
mesh.dbus_subscribe = function(...) return { program = "dbus:power" } end
mesh.dbus_call = function(_, req)
    if req.member == "Introspect" then
        return { success = true, body = { { value = '<node name="battery_hidpp_0"/><node name="battery_BAT0"/>' } } }
    end
    if req.path:find("battery_hidpp_0", 1, true) then
        return { success = true, body = { { value = {
            Type = { value = 5 }, PowerSupply = { value = false }, Percentage = { value = 97 }
        } } } }
    end
    reads += 1
    return { success = true, body = { { value = { Percentage = { value = level } } } } }
end
"#).exec().unwrap();
    ctx.call_init().unwrap();
    ctx.ensure_lua().unwrap().load("level = 70").exec().unwrap();
    let signal = |name: &str, invalidated: bool| serde_json::json!({
        "path": "/org/freedesktop/UPower/devices/battery_BAT0", "member": "PropertiesChanged",
        "body": [
            { "value": "org.freedesktop.UPower.Device" },
            { "value": if invalidated { serde_json::json!({}) } else { serde_json::json!({(name): 70}) } },
            { "value": if invalidated { serde_json::json!([name]) } else { serde_json::json!([]) } }
        ]
    }).to_string();
    ctx.run_stream_batch("dbus:power", &[signal("Unrelated", false)]).unwrap();
    assert_eq!(ctx.ensure_lua().unwrap().globals().get::<i64>("reads").unwrap(), 1);
    ctx.run_stream_batch("dbus:power", &[signal("Percentage", false), signal("State", true)]).unwrap();
    let result: (i64, i64) = ctx.ensure_lua().unwrap().load("return reads, state.level").eval().unwrap();
    assert_eq!(result, (2, 70));
    ctx.run_stream_batch("dbus:power", &[signal("Energy", true)]).unwrap();
    assert_eq!(ctx.ensure_lua().unwrap().globals().get::<i64>("reads").unwrap(), 3);
    ctx.run_stream_batch("dbus:power", &[
        serde_json::json!({ "member": "PropertiesChanged", "path": "/org/freedesktop/UPower/devices/line_power_AC" }).to_string(),
        serde_json::json!({ "member": "DeviceRemoved" }).to_string(),
    ]).unwrap();
    assert_eq!(ctx.ensure_lua().unwrap().globals().get::<i64>("reads").unwrap(), 4);
    ctx.run_stream_batch("dbus:power", &[
        serde_json::json!({ "member": "DeviceRemoved" }).to_string(),
    ]).unwrap();
    assert_eq!(ctx.ensure_lua().unwrap().globals().get::<i64>("reads").unwrap(), 5);
}

#[test]
fn native_network_events_ignore_unexposed_properties_and_keep_state_changes() {
    let mut ctx = BackendScriptContext::new("@test/network-signals");
    ctx.load_script(&bundled_backend_script(
        "../../../../modules/backend/networkmanager-network/src/main.luau",
    ))
    .unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(
            r#"
mesh.dbus_subscribe = function(...) return { program = "dbus:network" } end
mesh.exec = function(...) return { success = true, stdout = "", stderr = "" } end
"#,
        )
        .exec()
        .unwrap();
    ctx.call_init().unwrap();
    let signal = |fields: serde_json::Value, invalidated: serde_json::Value| {
        serde_json::json!({
            "member": "PropertiesChanged", "body": [
                { "signature": "s", "value": "org.freedesktop.NetworkManager.AccessPoint" },
                { "signature": "a{sv}", "value": fields },
                { "signature": "as", "value": invalidated }
            ]
        })
        .to_string()
    };
    ctx.run_stream_batch(
        "dbus:network",
        &[signal(
            serde_json::json!({"Bitrate": 100, "LastSeen": 42}),
            serde_json::json!([]),
        )],
    )
    .unwrap();
    assert_eq!(ctx.poll_interval_ms(), 60000);
    ctx.run_stream_batch(
        "dbus:network",
        &[signal(
            serde_json::json!({"Strength": 70}),
            serde_json::json!([]),
        )],
    )
    .unwrap();
    assert_eq!(ctx.poll_interval_ms(), 400);
    ctx.run_poll().unwrap();
    assert_eq!(ctx.poll_interval_ms(), 60000);
    ctx.run_stream_batch(
        "dbus:network",
        &[signal(
            serde_json::json!({}),
            serde_json::json!(["Connectivity"]),
        )],
    )
    .unwrap();
    assert_eq!(ctx.poll_interval_ms(), 400);
}

#[tokio::test(flavor = "multi_thread")]
async fn scoped_grants_gate_file_reads_signals_and_property_reads() {
    let root = temp_storage_root("scoped-grants");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("allowed"), "yes").unwrap();
    std::fs::write(root.join("other"), "no").unwrap();
    let mut ctx = BackendScriptContext::new_with_settings_and_capabilities(
        "@test/scoped-grants",
        serde_json::json!({ "root": root }),
        mesh_core_capability::CapabilitySet::from_ids([
            format!("fs.read:{}/allowed", root.display()),
            "dbus.subscribe:session:org.mesh.Allowed".to_string(),
            "dbus.read:session:org.mesh.Allowed:org.mesh.Allowed.Device".to_string(),
        ]),
    );
    ctx.load_script(
        r#"
state = {}
local function properties(interface, member)
    return mesh.dbus_call("session", {
        destination = "org.mesh.Allowed", path = "/org/mesh/Allowed",
        interface = "org.freedesktop.DBus.Properties", member = member,
        signature = "s", args = { interface },
    })
end
function start(self)
    local root = mesh.config().root
    state.allowed = mesh.read_file(root .. "/allowed").contents
    state.other = pcall(mesh.read_file, root .. "/other")
    state.escape = pcall(mesh.read_file, root .. "/other/../allowed")
    state.foreign_signals = mesh.dbus_subscribe("session", {
        sender = "org.mesh.Other", path_namespace = "/org/mesh/Other",
    })
    state.read_error = properties("org.mesh.Allowed.Device", "GetAll").error
    state.other_interface_error = properties("org.mesh.Allowed.Secret", "GetAll").error
    state.set_error = properties("org.mesh.Allowed.Device", "Set").error
    state.done = true
end
"#,
    )
    .unwrap();
    let initial = ctx.call_init().unwrap();
    let state = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        if let Some(state) = initial
            && state["done"] == true
        {
            return state;
        }
        loop {
            let BackendTaskRun { state, errors, .. } = ctx.run_due_tasks(std::time::Instant::now());
            assert!(errors.is_empty(), "{errors:?}");
            if let Some(state) = state
                && state["done"] == true
            {
                return state;
            }
            ctx.task_wakeup().notified().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(state["allowed"], "yes");
    assert_eq!(state["other"], false);
    assert_eq!(state["escape"], false);
    assert_eq!(state["foreign_signals"], false);
    let denied = |field: &str| {
        state[field]
            .as_str()
            .unwrap_or("")
            .starts_with("missing capability")
    };
    assert!(!denied("read_error"), "{state:?}");
    assert!(denied("other_interface_error"), "{state:?}");
    assert!(denied("set_error"), "{state:?}");
    let _ = std::fs::remove_dir_all(root);
}

// cargo test -p mesh-core-scripting live_dbus_providers_read_state -- --ignored --nocapture
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires live UPower and NetworkManager on the system bus"]
async fn live_dbus_providers_read_state() {
    for module in ["upower-power", "networkmanager-network"] {
        let manifest: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(format!(
                "{}/../../../../modules/backend/{module}/module.json",
                env!("CARGO_MANIFEST_DIR")
            ))
            .unwrap(),
        )
        .unwrap();
        let grants = manifest["mesh"]["uses"]["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .map(|grant| grant.as_str().unwrap().to_string())
            .collect::<Vec<_>>();
        let mut ctx = BackendScriptContext::new_with_capabilities(format!("@mesh/{module}"), grants);
        ctx.load_script(&bundled_backend_script(&format!(
            "../../../../modules/backend/{module}/src/main.luau"
        )))
        .unwrap();
        let mut state = ctx.call_init().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while state.as_ref().is_none_or(|state| state["available"] != true)
            && std::time::Instant::now() < deadline
        {
            let run = ctx.run_due_tasks(std::time::Instant::now());
            assert!(run.errors.is_empty(), "{:?}", run.errors);
            state = run.state.or(state);
            let _ = tokio::time::timeout(
                std::time::Duration::from_millis(200),
                ctx.task_wakeup().notified(),
            )
            .await;
        }
        println!("{module}: {state:?}");
        assert!(state.is_some_and(|state| state["available"] == true), "{module}");
    }
}

// cargo test -p mesh-core-scripting live_ext_workspace_records -- --ignored --nocapture
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a Wayland compositor advertising ext-workspace"]
async fn live_ext_workspace_records() {
    let mut ctx = BackendScriptContext::new_with_capabilities(
        "@test/workspaces",
        ["wayland.observe".to_string()],
    );
    ctx.load_script("function start() mesh.wayland_subscribe(\"workspace\") end")
        .unwrap();
    ctx.call_init().unwrap();
    let streams = ctx.stream_state();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    let mut records = Vec::new();
    while tokio::time::Instant::now() < deadline
        && !records.iter().any(|line: &String| line.contains("\"done\""))
    {
        let _ = tokio::time::timeout(
            std::time::Duration::from_millis(200),
            streams.wait_for_event(),
        )
        .await;
        for event in streams.drain_events() {
            match event.kind {
                StreamEventKind::Line(line) => records.push(line),
                other => println!("{other:?}"),
            }
        }
    }
    for record in &records {
        println!("{record}");
    }
    assert!(records.iter().any(|line| line.contains("\"added\"")));
    ctx.shutdown_streams().await;
}

// cargo test -p mesh-core-scripting live_hyprland_wm_reads_ext_workspaces -- --ignored --nocapture
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a running Hyprland session"]
async fn live_hyprland_wm_reads_ext_workspaces() {
    let manifest: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(format!(
            "{}/../../../../modules/backend/hyprland-wm/module.json",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap(),
    )
    .unwrap();
    let grants = |key: &str| {
        manifest["mesh"]["uses"][key]
            .as_array()
            .unwrap()
            .iter()
            .map(|grant| grant.as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    let required = grants("capabilities");
    let all = [required.clone(), grants("optionalCapabilities")].concat();
    for (label, granted) in [("required", required), ("required+optional", all)] {
        let mut ctx = BackendScriptContext::new_with_capabilities("@mesh/hyprland-wm", granted);
        ctx.load_script(&bundled_backend_script(
            "../../../../modules/backend/hyprland-wm/src/main.luau",
        ))
        .unwrap();
        let mut state = ctx.call_init().unwrap();
        let socket_granted = label != "required";
        // Every Hyprland workspace has a monitor, which only the request socket reports.
        let has_workspaces = |state: &Option<BackendState>| {
            state.as_ref().is_some_and(|state| {
                state["available"] == true
                    && state["workspaces"].as_array().is_some_and(|list| {
                        !list.is_empty()
                            && list.iter().all(|w| !socket_granted || w["output"].is_string())
                    })
            })
        };
        let mut started = state.is_some();
        let streams = ctx.stream_state();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !(started && has_workspaces(&state)) && std::time::Instant::now() < deadline {
            for event in streams.drain_events() {
                let result = match event.kind {
                    StreamEventKind::Line(line) => {
                        ctx.run_stream_batch_for_stream(&event.stream, &[line])
                    }
                    StreamEventKind::Exited(status) => {
                        ctx.run_stream_closed(&event.stream, status.success)
                    }
                    _ => Ok(None),
                };
                state = result.unwrap().or(state);
            }
            let run = ctx.run_due_tasks(std::time::Instant::now());
            assert!(run.errors.is_empty(), "{:?}", run.errors);
            if let Some(start) = run.start {
                start.unwrap();
                started = true;
            }
            state = run.state.or(state);
            let _ = tokio::time::timeout(
                std::time::Duration::from_millis(100),
                streams.wait_for_event(),
            )
            .await;
        }
        println!("{label}: {state:?}");
        assert!(started && has_workspaces(&state), "{label}");
        ctx.shutdown_streams().await;
    }
}

#[test]
fn launch_app_exists_only_with_its_capability() {
    let script = "function start()\nend\nfunction on_poll()\nif rawget(mesh, \"launch_app\") == nil then\nmesh.service.emit({ present = false })\nreturn\nend\nlocal result = mesh.launch_app(\"../escape\")\nmesh.service.emit({ present = true, ok = result.ok, error = result.error })\nend";

    let mut denied = BackendScriptContext::new_with_capabilities("@test/backend", []);
    denied.load_script(script).unwrap();
    let payload = denied.run_poll().unwrap().unwrap();
    assert_eq!(payload.get("present").and_then(|v| v.as_bool()), Some(false));

    let mut granted =
        BackendScriptContext::new_with_capabilities("@test/backend", ["exec.launch-app".into()]);
    granted.load_script(script).unwrap();
    let payload = granted.run_poll().unwrap().unwrap();
    assert_eq!(payload.get("present").and_then(|v| v.as_bool()), Some(true));
    assert_eq!(payload.get("ok").and_then(|v| v.as_bool()), Some(false));
    assert!(
        payload
            .get("error")
            .and_then(|v| v.as_str())
            .is_some_and(|error| error.contains("invalid desktop file id")),
        "{payload:?}"
    );
}

#[test]
fn missing_mesh_member_in_a_backend_names_the_member_and_line() {
    let mut ctx = BackendScriptContext::new("@test/strict-mesh");
    ctx.load_script("function start(self)\n\nmesh.sheel.show_surface('x')\nend")
        .unwrap();
    let message = ctx.call_init().unwrap_err().to_string();
    assert!(message.contains("mesh.sheel does not exist"), "{message}");
    assert!(message.contains("members:") && message.contains("service"), "{message}");
    assert!(message.contains(":3:"), "{message}");
}

#[test]
fn http_requires_its_capability_and_backend_start() {
    let script = "function start(self) mesh.http_request({ url = 'http://127.0.0.1:1/' }) end";
    let mut denied = BackendScriptContext::new("@test/http-denied");
    denied.load_script(script).unwrap();
    assert!(
        denied
            .call_init()
            .unwrap_err()
            .to_string()
            .contains("net.http")
    );
    let mut staged =
        BackendScriptContext::new_with_capabilities("@test/http-staged", ["net.http".into()]);
    assert!(
        staged
            .load_script(
                "mesh.http_request({ url = 'http://127.0.0.1:1/' }); function start(self) end"
            )
            .unwrap_err()
            .to_string()
            .contains("before start(self)")
    );
    let mut invalid =
        BackendScriptContext::new_with_capabilities("@test/http-input", ["net.http".into()]);
    invalid
        .load_script("function start(self) mesh.http_request({url = 'file:///etc/passwd'}) end")
        .unwrap();
    assert!(
        invalid
            .call_init()
            .unwrap_err()
            .to_string()
            .contains("HTTP")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn http_yields_the_backend_until_the_bounded_worker_completes() {
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let (release, wait) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut bytes = [0; 4096];
        stream.read(&mut bytes).unwrap();
        let released = wait.recv_timeout(Duration::from_secs(2)).is_ok();
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello")
            .unwrap();
        released
    });
    let mut ctx =
        BackendScriptContext::new_with_capabilities("@test/http-worker", ["net.http".into()]);
    ctx.load_script(&format!("state = {{}}; function start(self) local reply = mesh.http_request({{url = {url:?}}}); state = {{success = reply.success, body = reply.body}} end")).unwrap();
    assert!(
        ctx.call_init().unwrap().is_none(),
        "HTTP startup should suspend"
    );
    release.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let state = loop {
        let run = ctx.run_due_tasks(Instant::now());
        assert!(run.errors.is_empty(), "{:?}", run.errors);
        if let Some(start) = run.start {
            start.unwrap();
            break run.state.unwrap();
        }
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(2)).await;
    };
    assert!(server.join().unwrap(), "HTTP blocked the backend thread");
    assert_eq!(state["success"], true);
    assert_eq!(state["body"], "hello");
}

fn weather_contract(manifest: &serde_json::Value) -> mesh_core_service::CompiledContract {
    let interface = &manifest["mesh"]["interface"];
    mesh_core_service::contract::parse_compiled_contract(
        "mesh.weather",
        interface["version"].as_str().unwrap(),
        &interface["contract"],
    )
    .unwrap()
}

#[test]
fn weather_daily_forecast_is_an_additive_minor_revision() {
    let manifest: serde_json::Value = serde_json::from_str(&bundled_backend_script(
        "../../../../modules/interfaces/weather/module.json",
    ))
    .unwrap();
    assert_eq!(manifest["mesh"]["interface"]["version"], "1.1");
    let mut previous = manifest.clone();
    let contract = &mut previous["mesh"]["interface"]["contract"];
    contract["state"].as_object_mut().unwrap().remove("daily");
    contract["types"].as_object_mut().unwrap().remove("Day");
    let (previous, current) = (weather_contract(&previous), weather_contract(&manifest));
    let diff = mesh_core_service::diff_contracts_bidirectional(
        &previous.to_interface_contract(),
        &current.to_interface_contract(),
    );
    assert_eq!(
        diff.classification().consumer,
        mesh_core_service::CompatibilityClass::Additive,
        "{:?}",
        diff.consumer
    );
    assert!(
        diff.provider
            .breaking_changes()
            .all(|change| change.path == "types.Day"),
        "{:?}",
        diff.provider
    );
    let without_daily = serde_json::json!({
        "available": true, "location": "", "temperature": 1, "feels_like": 1, "unit": "C",
        "condition": "clear", "is_day": true, "hourly": [], "updated_at": 1,
    });
    assert!(current.state_warnings(&without_daily).is_empty());
    let mut incomplete = without_daily.clone();
    incomplete["daily"] = serde_json::json!([{"time": 1, "low": 2, "condition": "clear"}]);
    assert_eq!(current.state_warnings(&incomplete).len(), 1);
}

#[test]
fn weather_refresh_with_older_settings_cannot_replace_the_latest_forecast() {
    let config = |unit| serde_json::json!({"unit": unit, "latitude": 1, "longitude": 2});
    let (settings, updates) = tokio::sync::watch::channel(config("C"));
    let mut ctx = BackendScriptContext::new_with_live_settings_and_capabilities(
        "@mesh/open-meteo-weather",
        updates,
        mesh_core_capability::CapabilitySet::default(),
    );
    ctx.load_script(&bundled_backend_script(
        "../../../../modules/backend/open-meteo-weather/src/main.luau",
    ))
    .unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(
            r#"
        hold_celsius = false
        mesh.http_request = function(request)
            local fahrenheit = request.url:find("temperature_unit=fahrenheit", 1, true)
            if hold_celsius and not fahrenheit then task.sleep(0) end
            assert(request.url:find("sunrise,sunset,uv_index_max", 1, true))
            if partial then return {success = true, body = partial} end
            return { success = true, body = fahrenheit and [[{
                "current":{"temperature_2m":68,"apparent_temperature":66,"relative_humidity_2m":41,"wind_speed_10m":0},
                "hourly":{"time":[10800,21600,32400],"temperature_2m":[0,-4]},
                "daily":{"time":[1769990400,1770076800,1770163200,1770249600],
                         "weather_code":[0,61,null,95],
                         "temperature_2m_min":[55,48,null,50],"temperature_2m_max":[75,60,62,70.5],
                         "uv_index_max":[3.5],"sunrise":[1770000000],"sunset":[1770040000]}
            }]]
                or '{"current":{"temperature_2m":0,"apparent_temperature":0}}' }
        end
    "#,
        )
        .exec()
        .unwrap();
    ctx.call_init().unwrap();
    let initial = ctx.run_poll().unwrap().unwrap();
    assert_eq!(initial["unit"], "C");
    assert_eq!(initial["available"], true);
    assert_eq!(initial["feels_like"], 0);
    assert!(initial.get("high").is_none());
    ctx.ensure_lua()
        .unwrap()
        .globals()
        .set("hold_celsius", true)
        .unwrap();
    assert!(matches!(
        ctx.run_command_with_result("refresh", &serde_json::json!({}))
            .unwrap(),
        BackendCommandRun::Suspended { .. }
    ));
    settings.send_replace(config("F"));
    let updated = ctx.run_poll().unwrap().unwrap();
    assert_eq!(updated["temperature"], 68);
    assert_eq!(updated["low"], 55);
    assert_eq!(updated["high"], 75);
    assert_eq!(updated["humidity"], 41);
    assert_eq!(updated["wind_speed"], 0);
    assert_eq!(updated["uv_max"], 3.5);
    assert_eq!(updated["hourly"].as_array().unwrap().len(), 2);
    assert_eq!(updated["hourly"][0]["temperature"], 0);
    assert_eq!(updated["hourly"][1]["temperature"], -4);
    assert_eq!(updated["sunrise"], 1770000000);
    assert_eq!(updated["sunset"], 1770040000);
    assert_eq!(updated["unit"], "F");
    assert_eq!(
        updated["daily"],
        serde_json::json!([
            {"time": 1769990400, "low": 55, "high": 75, "condition": "clear"},
            {"time": 1770076800, "low": 48, "high": 60, "condition": "rain"},
            {"time": 1770249600, "low": 50, "high": 70.5, "condition": "storm"},
        ])
    );
    let contract = weather_contract(&serde_json::from_str(&bundled_backend_script(
        "../../../../modules/interfaces/weather/module.json",
    ))
    .unwrap());
    assert_eq!(contract.state_warnings(&initial), Vec::<String>::new());
    assert_eq!(contract.state_warnings(&updated), Vec::<String>::new());
    let completed = ctx.run_due_tasks(std::time::Instant::now());
    assert_eq!(completed.commands.len(), 1);
    let response = completed.commands.into_iter().next().unwrap().1.unwrap();
    assert_eq!(response.result["ok"], true);
    assert_eq!(completed.state.unwrap()["unit"], "F");
    for partial in [
        r#"{"current":{"temperature_2m":12}}"#,
        r#"{"current":{"apparent_temperature":12}}"#,
    ] {
        let lua = ctx.ensure_lua().unwrap();
        lua.globals().set("partial", partial).unwrap();
        let reply = ctx
            .run_command_finished("refresh", &serde_json::json!({}))
            .unwrap();
        assert_eq!(reply.result["ok"], false);
        ctx.ensure_lua()
            .unwrap()
            .load("assert(state.temperature == 68 and state.feels_like == 66)")
            .exec()
            .unwrap();
    }
}

#[test]
fn bundled_mpris_idles_on_its_follow_streams() {
    let script = bundled_backend_script("../../../../modules/backend/mpris-media/src/main.luau");
    let mut ctx = BackendScriptContext::new("@mesh/mpris-media");
    ctx.load_script(&script).unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(
            r#"
        mesh.exec_stream = function(program) return { id = 1, program = program } end
        mesh.exec = function() return { success = true, stdout = "Paused\tplayer\t1\t0\t\tA\tB\tC" } end
    "#,
        )
        .exec()
        .unwrap();
    ctx.call_init().unwrap();
    ctx.run_poll().unwrap();
    assert_eq!(ctx.poll_interval_ms(), 60_000, "both streams report changes while paused");
    let handle = ctx.stream_state().register("playerctl".into(), vec![]).unwrap();
    ctx.run_stream_closed(&handle, false).unwrap();
    assert_eq!(ctx.poll_interval_ms(), 10_000, "a closed stream returns to polling");
}

#[test]
fn bundled_mpris_publishes_playback_before_art_and_keeps_latest_track() {
    let script = bundled_backend_script("../../../../modules/backend/mpris-media/src/main.luau");
    let mut ctx =
        BackendScriptContext::new_with_capabilities("@mesh/mpris-media", ["net.http".into()]);
    let contract: serde_json::Value = serde_json::from_str(&bundled_backend_script(
        "../../../../modules/interfaces/media/module.json",
    ))
    .unwrap();
    let contract = mesh_core_service::contract::parse_interface_contract(
        "mesh.media",
        "1.0",
        &contract["mesh"]["interface"]["contract"],
    )
    .unwrap();
    ctx.set_event_registry(BackendEventRegistry::from_contract(&contract));
    ctx.load_script(&script).unwrap();
    ctx.ensure_lua().unwrap().load(r#"
        sample_line = "Playing\tplayer.instance2\t200000000\t42000000\thttps://example.test/first.png\tArtist\tAlbum\tFirst"
        downloads = 0
        streams = {}
        mesh.exec_stream = function(program, args)
            if args[2] == "metadata" then assert(args[4]:find("{{playerInstance}}", 1, true)) end
            streams[#streams + 1] = args[2]
            return { id = #streams, program = program }
        end
        last_args = {}
        mesh.exec = function(program, args)
            last_args = args
            return { success = true, stdout = sample_line }
        end
        mesh.http_request = function(spec)
            downloads += 1
            return { success = true, path = "/cache/" .. spec.url:match("([^/]+)$") }
        end
    "#).exec().unwrap();
    let initial = ctx.call_init().unwrap().unwrap();
    assert_eq!(initial["title"], "First");
    assert_eq!(initial["playback_state"], "playing");
    assert_eq!(initial["position"], 42.0);
    assert_eq!(initial["art_path"], "");
    assert_eq!(
        ctx.ensure_lua()
            .unwrap()
            .globals()
            .get::<u32>("downloads")
            .unwrap(),
        0
    );
    assert_eq!(
        ctx.ensure_lua()
            .unwrap()
            .globals()
            .get::<Table>("streams")
            .unwrap()
            .raw_len(),
        2
    );
    let latest = ctx.run_stream_batch("playerctl", &[
        "Playing\tplayer.instance2\t200000000\t1000000\thttps://example.test/old.png\tArtist\tAlbum\tOld".into(),
        "Paused\tplayer.instance2\t200000000\t9000000\thttps://example.test/latest.png\tArtist\tAlbum\tLatest".into(),
    ]).unwrap().unwrap();
    assert_eq!(latest["title"], "Latest");
    assert_eq!(latest["playback_state"], "paused");
    assert_eq!(latest["position"], 9.0);
    let run = ctx.run_due_tasks(std::time::Instant::now() + std::time::Duration::from_millis(10));
    assert!(run.errors.is_empty(), "{:?}", run.errors);
    let art = run.state.unwrap();
    assert_eq!(art["title"], "Latest");
    assert_eq!(art["playback_state"], "paused");
    assert_eq!(art["art_path"], "/cache/latest.png");
    assert_eq!(
        ctx.ensure_lua()
            .unwrap()
            .globals()
            .get::<u32>("downloads")
            .unwrap(),
        1
    );
    ctx.ensure_lua().unwrap().load(r#"
        sample_line = "Playing\tplayer.instance2\t200000000\t10000000\tfile:///art/local%20cover.png\tArtist\tAlbum\tLatest"
    "#).exec().unwrap();
    let resumed = ctx
        .run_stream_batch("playerctl", &["Playing".into()])
        .unwrap()
        .unwrap();
    assert_eq!(resumed["playback_state"], "playing");
    let args = ctx.ensure_lua().unwrap().globals().get::<Table>("last_args").unwrap();
    assert_eq!(args.get::<String>(1).unwrap(), "--player");
    assert_eq!(args.get::<String>(2).unwrap(), "player.instance2");
    let command = ctx.run_command_finished("play-pause", &serde_json::json!({})).unwrap();
    assert_eq!(command.result["ok"], true);

    assert_eq!(resumed["art_path"], "/art/local cover.png");
    ctx.ensure_lua().unwrap().load(r#"
        mesh.exec = function(_, args)
            if args[1] == "--player" then return { success = false } end
            return { success = true, stdout = "Paused\tsecond\t60000000\t3000000\t\tArtist\t\tAnother track" }
        end
    "#).exec().unwrap();
    let remaining = ctx.run_stream_batch("playerctl", &["".into()]).unwrap().unwrap();
    assert_eq!(remaining["available"], true);
    assert_eq!(remaining["player"], "second");
    assert_eq!(remaining["title"], "Another track");
    assert_eq!(remaining["art_path"], "");
    ctx.ensure_lua().unwrap().load("mesh.exec = function() return { success = false } end").exec().unwrap();
    let gone = ctx
        .run_stream_batch("playerctl", &["".into()])
        .unwrap()
        .unwrap();
    assert_eq!(gone["available"], false);
}

#[test]
fn bundled_demand_sources_close_and_reopen_without_accepting_stale_events() {
    for directory in [
        "atspi-accessibility",
        "cava-visualizer",
        "wpctl-audio-devices",
        "bluetoothctl-bluetooth",
        "power-profiles-daemon",
        "hyprland-display",
        "hyprland-input",
        "hyprland-keybinds",
        "nmcli-network-details",
        "timedatectl-time",
    ] {
        let path = format!("../../../../modules/backend/{directory}");
        let manifest: serde_json::Value =
            serde_json::from_str(&bundled_backend_script(&format!("{path}/module.json"))).unwrap();
        assert_eq!(
            manifest["mesh"]["implements"][0]["demand"], "consumers",
            "{directory}"
        );
        let root = temp_storage_root(directory);
        let mut ctx = BackendScriptContext::new_with_storage_root(format!("@mesh/{directory}"), &root);
        ctx.load_script(&bundled_backend_script(&format!("{path}/src/main.luau")))
            .unwrap();
        let lua = ctx.ensure_lua().unwrap().clone();
        lua.load(
            r#"
            opens, closes, reads = 0, 0, 0
            local function open()
                opens += 1
                return { program = "source", id = source_id }
            end
            mesh.exec_stream = open
            mesh.dbus_subscribe = open
            mesh.socket_stream = open
            mesh.pipewire_subscribe = open
            mesh.close_stream = function(source)
                assert(source.id == source_id)
                closes += 1
                return true
            end
            mesh.exec = function(program)
                reads += 1
                return { success = program == "sh", stdout = "/fake" }
            end
            mesh.socket_request = mesh.exec
            mesh.dbus_call = mesh.exec
            mesh.read_file = function()
                reads += 1
                return { success = false }
            end
            mesh.paths = { home = "/home/test", config = "/home/test/.config", runtime = "/tmp" }
            mesh.write_file = function() return { success = true } end
            mesh.watch_path = function() return nil end
        "#,
        )
        .exec()
        .unwrap();
        let count = |key| lua.globals().get::<u32>(key).unwrap();
        let sources = u32::from(directory != "hyprland-keybinds");
        ctx.set_has_consumers(false);
        ctx.call_init().unwrap();
        assert_eq!(count("opens"), 0, "{directory}");
        // Display restores the saved output settings once per compositor session.
        if directory != "hyprland-display" {
            assert_eq!(count("reads"), 0, "{directory}");
        }
        let mut previous = None;
        for cycle in 1..=3 {
            let stream = ctx
                .stream_state()
                .register("source".into(), vec![])
                .unwrap();
            lua.globals().set("source_id", stream.id().raw()).unwrap();
            let before = count("reads");
            ctx.set_has_consumers(true);
            ctx.run_demand_hook(true).unwrap();
            ctx.run_poll().unwrap();
            assert_eq!(count("opens"), cycle * sources, "{directory}");
            if directory != "cava-visualizer" {
                assert!(count("reads") > before, "{directory}");
            }
            let interval = ctx.poll_interval_ms();
            if let Some(old) = previous.take() {
                let reads = count("reads");
                ctx.run_stream_batch_for_stream(&old, &["configreloaded>>".into()])
                    .unwrap();
                ctx.run_stream_closed(&old, false).unwrap();
                assert_eq!(ctx.poll_interval_ms(), interval, "{directory}");
                assert_eq!(count("reads"), reads, "{directory}");
            }
            if directory == "cava-visualizer" {
                let state = ctx
                    .run_stream_batch_for_stream(&stream, &["510;610".into()])
                    .unwrap()
                    .unwrap();
                assert_eq!(state["active"], true);
                assert_eq!(interval, 0);
            } else if directory == "bluetoothctl-bluetooth" {
                ctx.run_stream_batch_for_stream(&stream, &["changed".into()])
                    .unwrap();
                assert_eq!(ctx.poll_interval_ms(), 2_000);
            }
            ctx.set_has_consumers(false);
            let state = ctx.run_demand_hook(false).unwrap();
            if directory == "cava-visualizer" {
                assert_eq!(state.unwrap()["active"], false);
            }
            assert_eq!(count("closes"), cycle * sources, "{directory}");
            previous = Some(stream);
        }
        drop(ctx);
        let _ = std::fs::remove_dir_all(root);
    }
}

#[test]
fn bundled_hyprland_providers_stay_idle_outside_hyprland() {
    for directory in [
        "hyprland-wm",
        "hyprland-apps",
        "hyprland-display",
        "hyprland-input",
        "hyprland-surface-geometry",
    ] {
        let root = temp_storage_root(directory);
        let mut ctx = BackendScriptContext::new_with_storage_root(format!("@mesh/{directory}"), &root);
        ctx.load_script(&bundled_backend_script(&format!(
            "../../../../modules/backend/{directory}/src/main.luau"
        )))
        .unwrap();
        ctx.ensure_lua()
            .unwrap()
            .load(
                r#"
            spawned = {}
            mesh.socket_stream = function() return nil end
            mesh.wayland_subscribe = function() return nil end
            mesh.exec = function(program, args)
                if program == "sh" then return { success = true, stdout = "" } end
                -- hyprland-wm looks for an instance once when the variable is unset.
                if args[1] == "instances" then return { success = true, stdout = "[]" } end
                spawned[#spawned + 1] = program .. " " .. table.concat(args, " ")
                return { success = false, stdout = "", stderr = "" }
            end
        "#,
            )
            .exec()
            .unwrap();
        ctx.call_init().unwrap();
        assert!(!ctx.start_pending(), "{directory}");
        ctx.run_poll().unwrap();
        let spawned = ctx.ensure_lua().unwrap().globals().get::<Table>("spawned").unwrap();
        assert_eq!(spawned.raw_len(), 0, "{directory} spawned {:?}", spawned.get::<String>(1));
        assert_eq!(ctx.poll_interval_ms(), 0, "{directory}");
        drop(ctx);
        let _ = std::fs::remove_dir_all(root);
    }
}

#[test]
fn bundled_cava_discards_superseded_frames_and_clears_on_exit() {
    let script =
        bundled_backend_script("../../../../modules/backend/cava-visualizer/src/main.luau");
    let mut ctx = BackendScriptContext::new("@mesh/cava-visualizer");
    ctx.load_script(&script).unwrap();
    let handle = ctx.stream_state().register("sh".into(), vec![]).unwrap();
    ctx.ensure_lua().unwrap().globals().set("source_id", handle.id().raw()).unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(
            r#"
        mesh.paths = { runtime = "/tmp" }
        mesh.write_file = function() return { success = true } end
        mesh.exec_stream = function(program) return { id = source_id, program = program } end
    "#,
        )
        .exec()
        .unwrap();
    ctx.call_init().unwrap();
    let frame = |level: u32| {
        (0..24)
            .map(|_| level.to_string())
            .collect::<Vec<_>>()
            .join(";")
    };
    let idle = ctx.run_stream_batch_for_stream(&handle, &[frame(0)]).unwrap().unwrap();
    assert_eq!(idle["available"], true);
    assert_eq!(idle["active"], false);
    let latest = ctx
        .run_stream_batch_for_stream(&handle, &[frame(1000), frame(250)])
        .unwrap()
        .unwrap();
    assert_eq!(latest["active"], true);
    assert_eq!(latest["bars"][0], 0.25);
    let repeated = ctx.run_stream_batch_for_stream(&handle, &[frame(252)]).unwrap().unwrap();
    assert_eq!(
        repeated.fingerprint(),
        latest.fingerprint(),
        "a frame that rounds to the published one publishes nothing new"
    );
    let silent = ctx.run_stream_batch_for_stream(&handle, &[frame(0)]).unwrap().unwrap();
    assert_eq!(silent["active"], false);
    assert_eq!(silent["bars"][0], 0.0);
    let noise = ctx.run_stream_batch_for_stream(&handle, &[frame(3)]).unwrap().unwrap();
    assert_eq!(noise.fingerprint(), silent.fingerprint(), "near-silent noise reads as silence");
    let closed = ctx.run_stream_closed(&handle, false).unwrap().unwrap();
    assert_eq!(closed["available"], false);
    assert_eq!(ctx.poll_interval_ms(), 5000);
}

/// Start a shipped provider with its manifest grants and return its settled
/// initial state and poll interval.
async fn start_live_backend(module: &str, directory: &str) -> (BackendState, u64) {
    let manifest: serde_json::Value = serde_json::from_str(&bundled_backend_script(&format!(
        "../../../../modules/backend/{directory}/module.json"
    )))
    .unwrap();
    let uses = &manifest["mesh"]["uses"];
    let grants = uses["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .chain(uses["optionalCapabilities"].as_array().into_iter().flatten())
        .map(|value| value.as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    let mut ctx = BackendScriptContext::new_with_capabilities(module, grants);
    ctx.load_script(&bundled_backend_script(&format!(
        "../../../../modules/backend/{directory}/src/main.luau"
    )))
    .unwrap();
    let mut initial = ctx.call_init().unwrap();
    while ctx.start_pending() {
        let run = settle(&mut ctx).await;
        assert!(run.errors.is_empty(), "{:?}", run.errors);
        initial = run.state.or(initial);
    }
    (initial.unwrap(), ctx.poll_interval_ms())
}

#[tokio::test]
#[ignore = "requires BlueZ on the system bus and bluetoothctl"]
async fn live_bluetooth_idles_on_bluez_signals() {
    let (state, poll_ms) =
        start_live_backend("@mesh/bluetoothctl-bluetooth", "bluetoothctl-bluetooth").await;
    println!("live bluetooth initial: {state:?}");
    assert_eq!(state["available"], true);
    assert_eq!(poll_ms, 60_000, "the signal subscription must replace polling");
}

#[tokio::test]
#[ignore = "requires NetworkManager with Wi-Fi and nmcli"]
async fn live_network_details_bus_scan_matches_nmcli() {
    let (state, _) = start_live_backend("@mesh/nmcli-network-details", "nmcli-network-details").await;
    let output = std::process::Command::new("nmcli")
        .args(["-t", "-e", "yes", "-f", "SSID,SECURITY", "device", "wifi", "list", "--rescan", "no"])
        .output()
        .unwrap();
    let label = |raw: &str| -> String {
        if raw.is_empty() || raw == "--" { "Open".into() }
        else if raw.contains("WPA3") { "WPA3".into() }
        else if raw.contains("WPA2") { "WPA2".into() }
        else if raw.contains("WPA1") { "WPA".into() }
        else if raw.contains("WEP") { "WEP".into() }
        else { raw.into() }
    };
    let mut expected: Vec<(String, String)> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let (ssid, security) = line.rsplit_once(':')?;
            let ssid = ssid.replace("\\:", ":");
            (!ssid.is_empty()).then(|| (ssid, label(security)))
        })
        .collect();
    expected.sort();
    expected.dedup_by(|a, b| a.0 == b.0);
    let mut actual: Vec<(String, String)> = state["networks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| (n["ssid"].as_str().unwrap().to_string(), n["security"].as_str().unwrap().to_string()))
        .collect();
    actual.sort();
    println!("bus: {actual:?}");
    assert_eq!(actual, expected);
}

#[tokio::test]
#[ignore = "requires a backlight device and brightnessctl"]
async fn live_backlight_idles_on_its_attribute_watch() {
    let (state, poll_ms) =
        start_live_backend("@mesh/backlight-brightness", "backlight-brightness").await;
    println!("live backlight initial: {state:?}");
    assert_eq!(state["available"], true);
    assert_eq!(poll_ms, 60_000, "the attribute watch must replace polling");
}

#[tokio::test]
#[ignore = "requires power-profiles-daemon on the system bus"]
async fn live_power_profiles_idle_on_daemon_signals() {
    let (state, poll_ms) =
        start_live_backend("@mesh/power-profiles-daemon", "power-profiles-daemon").await;
    println!("live power profiles initial: {state:?}");
    assert_eq!(state["available"], true);
    assert!(
        state["profiles"].as_array().is_some_and(|profiles| !profiles.is_empty()),
        "the daemon's profiles are read from its properties"
    );
    assert_eq!(poll_ms, 60_000, "the signal subscription must replace polling");
}

#[test]
fn network_details_reads_cached_access_points_and_reports_explicit_scan_failures() {
    let mut ctx = BackendScriptContext::new("@mesh/nmcli-network-details");
    ctx.load_script(&bundled_backend_script(
        "../../../../modules/backend/nmcli-network-details/src/main.luau",
    ))
    .unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(
            r#"
        scans = 0
        mesh.dbus_subscribe = function() return { program = "monitor" } end
        mesh.exec = function(_, args)
            if args[3] == "rescan" then
                scans += 1
                return { success = false, stderr = "scan unavailable" }
            end
            if args[7] == "wifi" and args[8] == "list" then
                assert(args[9] == "--rescan" and args[10] == "no")
                return { success = true, stdout = "*:Home:ap:1:2412:54:80:WPA2" }
            end
            return { success = true, stdout = "" }
        end
    "#,
        )
        .exec()
        .unwrap();
    let initial = ctx.call_init().unwrap().unwrap();
    assert_eq!(initial["networks"][0]["ssid"], "Home");
    assert_eq!(
        ctx.run_poll().unwrap().unwrap()["networks"][0]["active"],
        true
    );
    assert_eq!(
        ctx.ensure_lua()
            .unwrap()
            .globals()
            .get::<u32>("scans")
            .unwrap(),
        0
    );
    let response = ctx
        .run_command_finished("refresh", &serde_json::json!({}))
        .unwrap();
    assert_eq!(response.result["ok"], false);
    assert_eq!(response.result["error"], "scan unavailable");
    assert_eq!(
        ctx.ensure_lua()
            .unwrap()
            .globals()
            .get::<u32>("scans")
            .unwrap(),
        1
    );
}

#[test]
fn network_details_reads_access_points_from_the_bus_without_nmcli() {
    let mut ctx = BackendScriptContext::new("@mesh/nmcli-network-details");
    ctx.load_script(&bundled_backend_script(
        "../../../../modules/backend/nmcli-network-details/src/main.luau",
    ))
    .unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(
            r#"
        scan_calls = 0
        mesh.dbus_subscribe = function() return { program = "monitor" } end
        local function v(value) return { value = value } end
        local ap = function(ssid, mhz, strength, rsn, wpa, flags)
            local bytes = { string.byte(ssid, 1, -1) }
            return { Ssid = v(bytes), Frequency = v(mhz), Strength = v(strength), RsnFlags = v(rsn),
                WpaFlags = v(wpa), Flags = v(flags), HwAddress = v("AA:" .. ssid), MaxBitrate = v(270000) }
        end
        local objects = {
            ["/org/freedesktop/NetworkManager"] = { Devices = v({ "/dev/eth", "/dev/wlan" }) },
            ["/dev/eth"] = { DeviceType = v(1) },
            ["/dev/wlan"] = { DeviceType = v(2), AccessPoints = v({ "/ap/1", "/ap/2", "/ap/3", "/ap/4" }), ActiveAccessPoint = v("/ap/2") },
            ["/ap/1"] = ap("Cafe", 2437, 60, 0, 0, 0),
            ["/ap/2"] = ap("Home", 5180, 70, 0x500, 0, 1),
            ["/ap/3"] = ap("Home", 2412, 90, 0x100, 0, 1),
            ["/ap/4"] = ap("Office", 5955, 40, 0x100, 0, 1),
        }
        mesh.dbus_call = function(_, call)
            local props = objects[call.path]
            if not props then return { success = false, error = "no object" } end
            local wanted = call.args[1]
            if wanted:find("Wireless$") and call.path ~= "/dev/wlan" then return { success = false } end
            return { success = true, body = { { value = props } } }
        end
        mesh.exec = function(_, args)
            if args[7] == "wifi" and args[8] == "list" then scan_calls += 1 end
            return { success = true, stdout = "" }
        end
    "#,
        )
        .exec()
        .unwrap();
    let state = ctx.call_init().unwrap().unwrap();
    let networks = state["networks"].as_array().unwrap();
    let names: Vec<_> = networks.iter().map(|n| n["ssid"].as_str().unwrap()).collect();
    assert_eq!(names, ["Home", "Cafe", "Office"], "the active network first, then by signal");
    assert_eq!(networks[0]["active"], true);
    assert_eq!(networks[0]["security"], "WPA3");
    assert_eq!(networks[0]["channel"], 36);
    assert_eq!(networks[0]["band"], "5 GHz");
    assert_eq!(networks[0]["rate_mbps"], 270);
    assert_eq!(networks[1]["security"], "Open");
    assert_eq!(networks[1]["channel"], 6);
    assert_eq!(networks[2]["security"], "WPA2");
    assert_eq!(networks[2]["band"], "6 GHz");
    assert_eq!(
        ctx.ensure_lua().unwrap().globals().get::<u32>("scan_calls").unwrap(),
        0,
        "the scan list is not read through nmcli"
    );
}

#[test]
fn network_details_rereads_only_the_scan_list_on_strength_changes() {
    let mut ctx = BackendScriptContext::new("@mesh/nmcli-network-details");
    ctx.load_script(&bundled_backend_script(
        "../../../../modules/backend/nmcli-network-details/src/main.luau",
    ))
    .unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(
            r#"
        calls = {}
        strength = 80
        mesh.dbus_subscribe = function() return { program = "monitor" } end
        mesh.exec = function(_, args)
            local command = table.concat(args, " ", #args >= 8 and 6 or 1)
            calls[#calls + 1] = command
            if args[7] == "wifi" and args[8] == "list" then
                return { success = true, stdout = "*:Home:ap:1:2412:54:" .. strength .. ":WPA2" }
            end
            if args[3] == "DEVICE,TYPE,STATE" then
                return { success = true, stdout = "wlan0:wifi:connected" }
            end
            if args[7] == "show" and args[8] == "wlan0" then
                return { success = true, stdout = "GENERAL.CONNECTION:Home\nIP4.ADDRESS[1]:10.0.0.2/24" }
            end
            return { success = true, stdout = "" }
        end
    "#,
        )
        .exec()
        .unwrap();
    let initial = ctx.call_init().unwrap().unwrap();
    assert_eq!(initial["connection"]["signal"], 80);
    let lua = ctx.ensure_lua().unwrap().clone();
    lua.load("strength = 55; calls = {}").exec().unwrap();
    let signal = serde_json::json!({
        "member": "PropertiesChanged",
        "body": [
            {"value": "org.freedesktop.NetworkManager.AccessPoint"},
            {"value": {"Strength": {"signature": "y", "value": 55}}},
            {"value": []},
        ],
    });
    ctx.run_stream_batch("monitor", &[signal.to_string()]).unwrap();
    assert_eq!(ctx.poll_interval_ms(), 10_000);
    let state = ctx.run_poll().unwrap().unwrap();
    assert_eq!(state["connection"]["signal"], 55);
    assert_eq!(state["connection"]["ip4"], "10.0.0.2/24");
    assert_eq!(state["networks"][0]["signal"], 55);
    assert_eq!(
        lua.globals().get::<Table>("calls").unwrap().raw_len(),
        1,
        "a strength change reads only the scan list"
    );
    assert_eq!(ctx.poll_interval_ms(), 60_000);
}

#[tokio::test]
#[ignore = "requires a Hyprland session, PipeWire, NetworkManager and timedated"]
async fn live_settings_providers_idle_on_host_events() {
    for (module, directory) in [
        ("@mesh/hyprland-display", "hyprland-display"),
        ("@mesh/hyprland-input", "hyprland-input"),
        ("@mesh/wpctl-audio-devices", "wpctl-audio-devices"),
        ("@mesh/nmcli-network-details", "nmcli-network-details"),
        ("@mesh/timedatectl-time", "timedatectl-time"),
    ] {
        let (state, poll_ms) = start_live_backend(module, directory).await;
        println!("live {module}: poll={poll_ms} available={}", state["available"]);
        assert_eq!(state["available"], true, "{module}");
        assert_eq!(poll_ms, 60_000, "{module} must replace polling with host events");
    }
}

#[tokio::test]
#[ignore = "requires a live MPRIS player and playerctl"]
async fn live_mpris_publishes_playerctl_position() {
    let manifest: serde_json::Value = serde_json::from_str(&bundled_backend_script(
        "../../../../modules/backend/mpris-media/module.json",
    ))
    .unwrap();
    let grants = manifest["mesh"]["uses"]["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    let mut ctx = BackendScriptContext::new_with_capabilities("@mesh/mpris-media", grants);
    ctx.load_script(&bundled_backend_script(
        "../../../../modules/backend/mpris-media/src/main.luau",
    ))
    .unwrap();
    let mut initial = ctx.call_init().unwrap();
    while ctx.start_pending() {
        let run = settle(&mut ctx).await;
        assert!(run.errors.is_empty(), "{:?}", run.errors);
        initial = run.state.or(initial);
    }
    let initial = initial.unwrap();
    println!("live MPRIS initial: {initial:?}");
    assert_eq!(initial["available"], true);
    let mut state = ctx.run_poll().unwrap();
    while ctx.poll_in_flight() {
        let run = settle(&mut ctx).await;
        assert!(run.errors.is_empty(), "{:?}", run.errors);
        state = run.state.or(state);
    }
    let state = state.unwrap();
    println!("live MPRIS poll: {state:?}");
    let player = state["player"].as_str().unwrap();
    let sampled = std::process::Command::new("playerctl")
        .args(["--player", player, "position"])
        .output()
        .unwrap();
    assert!(sampled.status.success());
    let actual = String::from_utf8(sampled.stdout)
        .unwrap()
        .trim()
        .parse::<f64>()
        .unwrap();
    let reported = state["position"].as_f64().unwrap();
    assert!(
        (actual - reported).abs() < 2.0,
        "playerctl={actual}, provider={reported}"
    );
    ctx.call_stop_async().await.unwrap();
    ctx.shutdown_streams().await;
}

#[test]
fn hyprland_keybinds_list_only_the_bind_a_chord_ends_up_with() {
    let script =
        bundled_backend_script("../../../../modules/backend/hyprland-keybinds/src/main.luau");
    let mut ctx = BackendScriptContext::new("@mesh/hyprland-keybinds");
    ctx.load_script(&script).unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(
            r#"
mesh.exec = function() return { success = true, stderr = "", stdout = "/home/test" } end
mesh.watch_path = function() return nil end
local files = {
    ["hyprland/keybinds.lua"] = [==[
--##! Launcher
hl.bind("SUPER + D", hl.dsp.global("quickshell:overview"), { description = "Overview" })
--##! Shell
hl.bind("Shift + Super + n", hl.dsp.global("quickshell:sidebar"), { description = "Sidebar" })
hl.bind("SUPER + M", hl.dsp.global("quickshell:media"), { description = "Media" })
hl.bind("SUPER + W", hl.dsp.exec_cmd("a"), { description = "First of two" })
hl.bind("SUPER + W", hl.dsp.exec_cmd("b"), { description = "Second of two" })
]==],
    ["custom/keybinds.lua"] = [==[
local function replace_bind(keys, dispatcher, options)
    hl.unbind(keys)
    hl.bind(keys, dispatcher, options)
end
replace_bind("SUPER + M", hl.dsp.exec_cmd("wlogout"))
]==],
    ["mesh/generated.lua"] = [==[
--##! MESH
hl.unbind("SUPER + D")
hl.bind("SUPER + D", hl.dsp.exec_cmd("mesh-shell surface toggle launcher"), { description = "Toggle launcher" })
hl.unbind("SUPER + SHIFT + N")
hl.bind("SUPER + SHIFT + N", hl.dsp.exec_cmd("mesh-shell surface toggle notifications"), { description = "Toggle notifications" })
]==],
}
mesh.read_file = function(path)
    local contents = files[path:match("/hypr/(.*)$")]
    return { success = contents ~= nil, contents = contents }
end
"#,
        )
        .exec()
        .unwrap();
    let outcome = ctx
        .run_command_finished("refresh", &serde_json::json!({}))
        .unwrap();
    let state = outcome.state.expect("refresh publishes state");
    let listed = state["sections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|section| {
            let comments = section["binds"].as_array().unwrap().iter();
            let comments = comments.map(|bind| bind["comment"].as_str().unwrap().to_owned());
            (
                section["name"].as_str().unwrap(),
                comments.collect::<Vec<_>>(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        listed,
        [
            (
                "Shell",
                vec!["First of two".to_owned(), "Second of two".to_owned()]
            ),
            (
                "MESH",
                vec![
                    "Toggle launcher".to_owned(),
                    "Toggle notifications".to_owned()
                ]
            ),
        ]
    );
}

#[test]
fn hyprland_keybinds_group_described_binds_by_section_comment() {
    let script = bundled_backend_script("../../../../modules/backend/hyprland-keybinds/src/main.luau");
    let mut ctx = BackendScriptContext::new("@mesh/hyprland-keybinds");
    ctx.load_script(&script).unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(
            r#"
mesh.paths = { home = "/home/test" }
mesh.exec = function(program, args)
    return { success = true, stderr = "", stdout = "/home/test" }
end
mesh.watch_path = function() return nil end
mesh.read_file = function(path)
    if path ~= "/home/test/.config/hypr/hyprland/keybinds.lua" then
        return { success = false }
    end
    return { success = true, contents = [==[
--##! Shell
hl.bind("SUPER + SUPER_L", hl.dsp.global("quickshell:searchToggleRelease"), { description = "Shell: Toggle search" })
hl.bind("SUPER + V", hl.dsp.global("quickshell:overviewClipboardToggle"))
hl.bind("CTRL + SUPER + T", hl.dsp.global("quickshell:wallpaperSelectorToggle"),
    { description = "Shell: Change wallpaper" })
--##! Window
replace_bind("SUPER + S", hl.dsp.layout("togglesplit"), { description = "Window: Toggle split" })
hl.bind("SUPER + SHIFT + F", hl.dsp.window.float({ action = "toggle" }), { description = "Float/Tile" })
-- hl.bind("SUPER + X", hl.dsp.exec_cmd("x"), { description = "Commented out" })
]==] }
end
"#,
        )
        .exec()
        .unwrap();

    let outcome = ctx
        .run_command_finished("refresh", &serde_json::json!({}))
        .unwrap();
    let state = outcome.state.expect("refresh publishes state");
    assert_eq!(
        state,
        serde_json::json!({
            "available": true,
            "sections": [
                { "name": "Shell", "binds": [
                    { "mods": ["Super"], "key": "SUPER_L", "comment": "Toggle search" },
                    { "mods": ["Ctrl", "Super"], "key": "T", "comment": "Change wallpaper" },
                ] },
                { "name": "Window", "binds": [
                    { "mods": ["Super"], "key": "S", "comment": "Toggle split" },
                    { "mods": ["Super", "Shift"], "key": "F", "comment": "Float/Tile" },
                ] },
            ],
        })
    );
}

#[test]
fn bundled_hyprland_provider_loads_with_its_glass_commands() {
    let script = bundled_backend_script("../../../../modules/backend/hyprland-wm/src/main.luau");
    let mut ctx = BackendScriptContext::new("@mesh/hyprland-wm");
    ctx.load_script(&script).unwrap();
    let globals = ctx.ensure_lua().unwrap().globals();
    for handler in [
        "start",
        "on_stream_line",
        "on_command_set_glass_strength",
        "on_command_set_glass_enabled",
    ] {
        assert!(globals.get::<Function>(handler).is_ok(), "missing {handler}");
    }
}

#[test]
fn hyprland_surface_geometry_reports_local_logical_pixels_and_coalesces_layer_events() {
    let mut ctx = BackendScriptContext::new("@mesh/hyprland-surface-geometry");
    ctx.load_script(&bundled_backend_script(
        "../../../../modules/backend/hyprland-surface-geometry/src/main.luau",
    ))
    .unwrap();
    ctx.ensure_lua().unwrap().load(r#"
mesh.exec = function(_, args) return {success=true,stdout=args[2]:find("XDG_RUNTIME",1,true) and "/run/user/5" or "hypr"} end
mesh.socket_stream = function(_) return {program="geometry"} end
reads = 0
plugins = '[{"name":"hyprbars"},{"name":"Hyprglass"}]'
mesh.socket_request = function(_, request)
    reads += 1
    if request == "j/plugin list" then return {success=true,response=plugins} end
    if request == "j/monitors" then return {success=true,response='[{"name":"A","x":-640,"y":500,"scale":2},{"name":"B","x":0,"y":800}]'} end
    return {success=true,response='{"A":{"levels":{"0":[{"namespace":"wall:blur","pid":14,"x":-647,"y":528,"w":360,"h":200},{"namespace":"invalid","w":0}]}},"B":{"levels":{"3":[{"namespace":"bar","pid":81,"x":0,"y":800,"w":640,"h":24}]}}}'}
end
"#).exec().unwrap();
    let initial = ctx.call_init().unwrap().unwrap();
    let rows = initial["surfaces"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[0],
        serde_json::json!({"output":"A","namespace":"wall:blur","pid":14,"x":-7,"y":28,"width":360,"height":200,"layer":"background","stack":1})
    );
    assert_eq!(rows[1]["layer"], "overlay");
    assert_eq!(initial["compositor_refraction"], true);
    ctx.run_stream_batch("geometry", &["activewindow>>unused".into()])
        .unwrap();
    assert_eq!(ctx.poll_interval_ms(), 60000);
    ctx.run_stream_batch(
        "geometry",
        &["openlayer>>bar".into(), "closelayer>>other".into()],
    )
    .unwrap();
    assert_eq!(ctx.poll_interval_ms(), 100);
    assert_eq!(
        ctx.ensure_lua()
            .unwrap()
            .globals()
            .get::<i64>("reads")
            .unwrap(),
        3
    );
    ctx.run_poll().unwrap();
    assert_eq!(
        ctx.ensure_lua()
            .unwrap()
            .globals()
            .get::<i64>("reads")
            .unwrap(),
        6
    );
    ctx.ensure_lua()
        .unwrap()
        .load("plugins = '[]'")
        .exec()
        .unwrap();
    let state = ctx.run_poll().unwrap().unwrap();
    assert_eq!(state["compositor_refraction"], false);
    assert_eq!(ctx.poll_interval_ms(), 60000);
}

#[tokio::test]
#[ignore = "requires a running Hyprland compositor with a mapped layer"]
async fn hyprland_surface_geometry_reads_live_layers_through_the_host() {
    let (state, poll_ms) = start_live_backend(
        "@mesh/hyprland-surface-geometry",
        "hyprland-surface-geometry",
    )
    .await;
    assert_eq!(poll_ms, 60000);
    assert_eq!(state["available"], true);
    let layers = state["surfaces"].as_array().unwrap();
    assert!(!layers.is_empty());
    assert!(
        layers
            .iter()
            .all(|layer| layer["pid"].as_f64().unwrap() > 0.0
                && !layer["output"].as_str().unwrap().is_empty())
    );
}

#[test]
fn desktop_notifications_emit_fresh_popup_events_with_sender_and_profile_silence() {
    use serde_json::json;
    let manifest: serde_json::Value = serde_json::from_str(&bundled_backend_script(
        "../../../../modules/interfaces/notifications/module.json",
    ))
    .unwrap();
    let interface = &manifest["mesh"]["interface"];
    let contract = mesh_core_service::contract::parse_interface_contract(
        "mesh.notifications",
        interface["version"].as_str().unwrap(),
        &interface["contract"],
    )
    .unwrap();
    let mut ctx = BackendScriptContext::new_with_settings(
        "@mesh/freedesktop-notifications",
        json!({"muted_apps":"Quiet app"}),
    );
    ctx.set_event_registry(BackendEventRegistry::from_contract(&contract));
    let mut script = bundled_backend_script(
        "../../../../modules/backend/freedesktop-notifications/src/main.luau",
    );
    script.insert_str(
        0,
        "local os = {time = function() return mesh.fixture_time() end}\n",
    );
    script.push_str(
        r#"
function on_command_deliver(self)
    on_stream_event(self, {type = "line", stream = {id = 1}, line = mesh.service.payload().line})
    return {ok = true}
end"#,
    );
    ctx.load_script(&script).unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(
            r#"
        clock = 1000
        mesh.fixture_time = function() return clock end
        mesh.dbus_serve = function() return {id = 1} end
        mesh.dbus_reply = function(_, _, body) assert(#body == 1 and type(body[1]) == "number") end
    "#,
        )
        .exec()
        .unwrap();
    ctx.call_init().unwrap();
    let shown = |id: u32, changes: serde_json::Value| {
        let mut popup = json!({"id":id,"silent":false,"dnd":false,"urgency":1,
            "category":"","sound_name":"","sound_file":""});
        mesh_core_config::merge_json(&mut popup, &changes);
        popup
    };
    let deliver = |ctx: &mut BackendScriptContext, app, replaces, hints| {
        let call = json!({"type":"call","id":9,"member":"Notify",
            "body":[app,replaces,"","Summary","Body",[],hints,0]});
        ctx.run_command_finished("deliver", &json!({"line":call.to_string()}))
            .unwrap();
        ctx.drain_events()
            .into_iter()
            .map(|event| {
                assert_eq!(event.name, "PopupShown");
                event.payload
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        deliver(&mut ctx, "Chat", 0, json!({})),
        [shown(1, json!({}))]
    );
    assert!(deliver(&mut ctx, "Chat", 1, json!({})).is_empty());
    let flood = json!({"type":"call","id":9,"member":"Notify",
        "body":["Chat",1,"","s".repeat(100_000),"é".repeat(100_000),[],{},0]});
    ctx.run_command_finished("deliver", &json!({"line":flood.to_string()}))
        .unwrap();
    let sizes: (usize, usize) = ctx
        .ensure_lua()
        .unwrap()
        .load("return #state.notifications[1].summary, #state.notifications[1].body")
        .eval()
        .unwrap();
    assert!(sizes.0 <= 520 && sizes.1 <= 8200, "{sizes:?}");
    assert_eq!(
        deliver(
            &mut ctx,
            "Chat",
            0,
            json!({"suppress-sound":{"signature":"b","value":true}})
        ),
        [shown(2, json!({"silent":true}))]
    );
    assert!(deliver(&mut ctx, "Quiet app", 0, json!({})).is_empty());
    assert_eq!(
        deliver(&mut ctx, "Quiet app", 0, json!({"urgency":2})),
        [shown(4, json!({"silent":true,"urgency":2}))]
    );
    ctx.run_command_finished("set_dnd", &json!({"enabled":true}))
        .unwrap();
    assert!(deliver(&mut ctx, "Chat", 0, json!({})).is_empty());
    assert_eq!(
        deliver(&mut ctx, "Chat", 0, json!({"urgency":2})),
        [shown(6, json!({"dnd":true,"urgency":2}))]
    );
    let advance = |ctx: &mut BackendScriptContext, now| {
        ctx.ensure_lua()
            .unwrap()
            .globals()
            .set("clock", now)
            .unwrap();
    };
    ctx.run_command_finished("snooze", &json!({"minutes":15}))
        .unwrap();
    advance(&mut ctx, 1899);
    assert_eq!(ctx.run_poll().unwrap().unwrap()["dnd_until"], 1900);
    assert!(deliver(&mut ctx, "Chat", 0, json!({})).is_empty());
    advance(&mut ctx, 1900);
    assert_eq!(
        deliver(&mut ctx, "Chat", 0, json!({})),
        [shown(8, json!({}))]
    );
    let hint = |value: serde_json::Value| json!({"signature":"s","value":value});
    assert_eq!(
        deliver(
            &mut ctx,
            "Chat",
            0,
            json!({"category":hint(json!("im.received")),"sound-name":hint(json!("message")),
                "sound-file":hint(json!("x".repeat(5000)))})
        ),
        [shown(9, json!({"category":"im.received","sound_name":"message"}))]
    );
    ctx.run_command_finished("snooze", &json!({"minutes":60}))
        .unwrap();
    advance(&mut ctx, 5500);
    let expired = ctx.run_poll().unwrap().unwrap();
    assert_eq!(expired["dnd"], false);
    assert_eq!(expired["dnd_until"], 0);
    ctx.run_command_finished("snooze", &json!({"minutes":15}))
        .unwrap();
    ctx.run_command_finished("set_dnd", &json!({"enabled":true}))
        .unwrap();
    advance(&mut ctx, 6500);
    let indefinite = ctx.run_poll().unwrap().unwrap();
    assert_eq!(indefinite["dnd"], true);
    assert_eq!(indefinite["dnd_until"], 0);
}

// cargo test -p mesh-core-scripting --release --lib -- task_exec_latency_profile --ignored --nocapture
#[tokio::test]
#[ignore = "release-only suspended mesh.exec latency benchmark"]
async fn task_exec_latency_profile() {
    assert!(!cfg!(debug_assertions), "run with --release");
    for run in 0..3 {
        let mut ctx = BackendScriptContext::new_with_capabilities(
            "@test/task-exec-profile",
            ["exec.argv:true:[]".to_string()],
        );
        ctx.load_script(
            "state = {}; function start(self) for _ = 1, 200 do assert(mesh.exec('true', {}).success) end; state = {done = true} end",
        )
        .unwrap();
        let started = std::time::Instant::now();
        assert!(ctx.call_init().unwrap().is_none(), "start should suspend");
        loop {
            let due = ctx.run_due_tasks(std::time::Instant::now());
            assert!(due.errors.is_empty(), "{:?}", due.errors);
            if let Some(start) = due.start {
                start.unwrap();
                break;
            }
            let wakeup = ctx.task_wakeup();
            tokio::select! {
                _ = wakeup.notified() => {}
                _ = tokio::time::sleep(std::time::Duration::from_millis(5)) => {}
            }
        }
        eprintln!(
            "suspended exec: program=true calls=200 run={run} total={:?}",
            started.elapsed()
        );
    }
}

const WPCTL_STATUS_WITH_STREAM_PORTS: &str = "PipeWire 'pipewire-0' [1.4.0]
Audio
 ├─ Sinks:
 │  *   57. Speaker                                [vol: 0.50 MUTED]
 ├─ Sources:
 │  *   58. Microphone                             [vol: 0.80] [MUTED]
 └─ Streams:
        107. cava
             69. input_FL        < ALC257 Analog:monitor_FL	[paused]
             94. monitor_FL
        112. firefox
             113. output_FL      > Speaker:playback_FL	[active]
             114. output_FR

Video
";

fn wpctl_audio_devices(capabilities: &[&str]) -> BackendScriptContext {
    let script =
        bundled_backend_script("../../../../modules/backend/wpctl-audio-devices/src/main.luau");
    let mut ctx = BackendScriptContext::new_with_capabilities(
        "@mesh/wpctl-audio-devices",
        capabilities.iter().map(|capability| capability.to_string()),
    );
    ctx.load_script(&script).unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(format!(
            r#"
exec_calls = {{}}
subscribes = 0
subscribe_result = {{ program = "pipewire" }}
mesh.pipewire_snapshot = function() return {{ success = false }} end
mesh.pipewire_subscribe = function()
    subscribes += 1
    return subscribe_result
end
mesh.exec = function(program, args)
    exec_calls[#exec_calls + 1] = args[1] .. " " .. tostring(args[2])
    if args[1] == "status" then
        return {{ success = true, stdout = {WPCTL_STATUS_WITH_STREAM_PORTS:?}, stderr = "", code = 0 }}
    end
    return {{ success = true, stdout = "Volume: 0.40", stderr = "", code = 0 }}
end
"#
        ))
        .exec()
        .unwrap();
    ctx
}

/// Ports listed beneath a stream are not streams: reading each one's volume
/// spawned a wpctl per port on every refresh.
#[test]
fn bundled_wpctl_audio_devices_reads_streams_without_their_ports() {
    let mut ctx = wpctl_audio_devices(&["pipewire.observe"]);
    ctx.call_init().unwrap();
    let state = ctx.run_poll().unwrap().unwrap();
    assert_eq!(state["sinks"][0]["muted"], true);
    assert_eq!(state["sources"][0]["muted"], true);
    assert_eq!(state["sinks"][0]["volume"], 50);
    let streams: Vec<_> = state["streams"]
        .as_array()
        .unwrap()
        .iter()
        .map(|stream| stream["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(streams, ["firefox"]);
    let calls = ctx
        .ensure_lua()
        .unwrap()
        .globals()
        .get::<Table>("exec_calls")
        .unwrap();
    let calls: Vec<String> = calls.sequence_values().map(Result::unwrap).collect();
    assert!(
        calls
            .iter()
            .all(|call| call == "status nil" || call == "get-volume 112"),
        "{calls:?}"
    );
}

/// A native monitor that closes is retried on the next poll instead of
/// leaving the provider polling wpctl every few seconds for good.
#[test]
fn bundled_wpctl_audio_devices_resubscribes_after_its_monitor_closes() {
    let mut ctx = wpctl_audio_devices(&["pipewire.observe"]);
    let handle = ctx.stream_state().register("pipewire".into(), vec![]).unwrap();
    ctx.ensure_lua().unwrap().globals().get::<Table>("subscribe_result").unwrap()
        .set("id", handle.id().raw()).unwrap();
    ctx.call_init().unwrap();
    assert_eq!(ctx.poll_interval_ms(), 60_000);
    ctx.run_stream_closed(&handle, false).unwrap();
    assert_eq!(ctx.poll_interval_ms(), 3_000);
    ctx.run_poll().unwrap();
    let subscribes: i64 = ctx.ensure_lua().unwrap().globals().get("subscribes").unwrap();
    assert_eq!(subscribes, 2);
    assert_eq!(ctx.poll_interval_ms(), 60_000);
}

/// Once its native monitor has failed, pipewire-audio watches pw-mon, which
/// reports every wpctl run as a client; the safety poll returns it to the
/// native monitor and stops pw-mon.
#[test]
fn bundled_pipewire_backend_returns_from_pw_mon_to_the_native_monitor() {
    let script = bundled_backend_script("../../../../modules/backend/pipewire-audio/src/main.luau");
    let mut ctx = BackendScriptContext::new_with_capabilities(
        "@mesh/pipewire-audio",
        [
            "pipewire.observe".to_string(),
            "exec.argv:pw-mon:[\"--hide-props\",\"--hide-params\",\"--print-separator\"]"
                .to_string(),
        ],
    );
    ctx.load_script(&script).unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(
            r#"
native_available = true
closed = {}
mesh.pipewire_subscribe = function()
    return native_available and { program = "pipewire" } or false
end
mesh.exec_stream = function(program, _args)
    return program == "pw-mon" and { program = program, id = 9, generation = 0 } or false
end
mesh.close_stream = function(handle)
    closed[#closed + 1] = handle.program
    return true
end
mesh.exec = function(_program, _args)
    return { success = true, stdout = "Volume: 0.40", stderr = "", code = 0 }
end
"#,
        )
        .exec()
        .unwrap();
    ctx.call_init().unwrap();
    let native = ctx.stream_state().register("pipewire".into(), vec![]).unwrap();
    // Closing at once: the native monitor is failing, so pw-mon takes over.
    ctx.run_stream_closed(&native, false).unwrap();
    let lua = ctx.ensure_lua().unwrap();
    assert_eq!(lua.globals().get::<Table>("closed").unwrap().raw_len(), 0);
    ctx.run_poll().unwrap();
    let closed: Vec<String> = ctx
        .ensure_lua()
        .unwrap()
        .globals()
        .get::<Table>("closed")
        .unwrap()
        .sequence_values()
        .map(Result::unwrap)
        .collect();
    assert_eq!(closed, ["pw-mon"]);
    assert_eq!(ctx.poll_interval_ms(), 30_000);
}

fn vm_bytes(ctx: &BackendScriptContext) -> usize {
    ctx.lua.as_ref().map_or(0, mlua::Lua::used_memory)
}

/// Reports the bytes each shipped provider's VM holds from the allocator at
/// every startup stage and after 40 poll rounds. Providers in `STARTED` only
/// read host state in `start(self)`; the others claim bus names or start
/// daemons, so they are measured after load only. Setting
/// `MESH_BACKEND_VM_DEFAULT_GC` restores Luau's default collector pacing
/// after startup for comparison.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "measurement: starts read-only shipped providers against the live session"]
async fn report_bundled_backend_vm_memory() {
    const STARTED: &[&str] = &[
        "proc-system",
        "sysfs-hardware",
        "device-info",
        "timedatectl-time",
        "upower-power",
        "backlight-brightness",
        "hyprland-keybinds",
        "networkmanager-network",
        "hyprland-wm",
        "hyprland-apps",
        "hyprland-display",
        "hyprland-input",
        "power-profiles-daemon",
    ];
    let bare = mlua::Lua::new();
    println!("bare Lua::new(): {} B", bare.used_memory());
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../modules/backend");
    let mut directories = std::fs::read_dir(&root)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().join("src/main.luau").is_file())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    directories.sort();
    println!("provider | source | host api | loaded | started | after 40 polls | full gc");
    let mut totals = [0usize; 3];
    let mut contexts = Vec::new();
    for directory in directories {
        let manifest: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(root.join(&directory).join("module.json")).unwrap(),
        )
        .unwrap();
        let uses = &manifest["mesh"]["uses"];
        let grants = uses["capabilities"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(uses["optionalCapabilities"].as_array().into_iter().flatten())
            .filter_map(|value| value.as_str().map(str::to_string))
            .collect::<Vec<_>>();
        let source = std::fs::read_to_string(root.join(&directory).join("src/main.luau")).unwrap();
        let mut ctx = BackendScriptContext::new_with_capabilities(
            manifest["name"].as_str().unwrap_or(&directory),
            grants,
        );
        ctx.ensure_lua().unwrap();
        let host_api = vm_bytes(&ctx);
        if let Err(error) = ctx.load_script(&source) {
            println!("{directory}: load failed: {error}");
            continue;
        }
        let loaded = vm_bytes(&ctx);
        let mut started = None;
        if STARTED.contains(&directory.as_str()) {
            match ctx.call_init() {
                Ok(_) => {
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                    while ctx.start_pending() && std::time::Instant::now() < deadline {
                        let _ = tokio::time::timeout(
                            std::time::Duration::from_millis(200),
                            ctx.task_wakeup().notified(),
                        )
                        .await;
                        ctx.run_due_tasks(std::time::Instant::now());
                    }
                    started = Some(vm_bytes(&ctx));
                }
                Err(error) => println!("{directory}: start failed: {error}"),
            }
        }
        contexts.push((directory, source.len(), host_api, loaded, started, ctx));
    }
    if std::env::var_os("MESH_BACKEND_VM_DEFAULT_GC").is_some() {
        for (.., ctx) in &contexts {
            ctx.lua.as_ref().unwrap().gc_inc(200, 200, 0);
        }
    }
    let cpu_time = || {
        let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
        // SAFETY: getrusage fills the provided struct for the calling process.
        let usage = unsafe {
            libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr());
            usage.assume_init()
        };
        let micros = |time: libc::timeval| time.tv_sec as u64 * 1_000_000 + time.tv_usec as u64;
        std::time::Duration::from_micros(micros(usage.ru_utime) + micros(usage.ru_stime))
    };
    let cpu_before = cpu_time();
    let poll_started = std::time::Instant::now();
    let mut peak = 0usize;
    for _ in 0..40 {
        for (directory, .., started, ctx) in &mut contexts {
            if started.is_none() {
                continue;
            }
            if let Err(error) = ctx.run_poll() {
                println!("{directory}: poll failed: {error}");
            }
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            let mut busy = false;
            for (.., ctx) in &mut contexts {
                ctx.run_due_tasks(std::time::Instant::now());
                busy |= ctx.poll_in_flight();
            }
            if !busy || std::time::Instant::now() > deadline {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }
        peak = peak.max(contexts.iter().map(|(.., ctx)| vm_bytes(ctx)).sum());
    }
    println!(
        "40 poll rounds: {:?} wall, {:?} process cpu, peak total {peak} B",
        poll_started.elapsed(),
        cpu_time() - cpu_before
    );
    for (directory, source, host_api, loaded, started, ctx) in &mut contexts {
        let settled = vm_bytes(ctx);
        let lua = ctx.lua.as_ref().unwrap();
        lua.gc_collect().unwrap();
        lua.gc_collect().unwrap();
        let collected = vm_bytes(ctx);
        totals[0] += *loaded;
        totals[1] += settled;
        totals[2] += collected;
        println!(
            "{directory} | {source} | {host_api} | {loaded} | {} | {settled} | {collected}",
            started.map_or("-".to_string(), |bytes| bytes.to_string()),
        );
    }
    println!(
        "{} VMs: loaded {} B, settled {} B, after full gc {} B",
        contexts.len(),
        totals[0],
        totals[1],
        totals[2]
    );
}

/// Each check runs a shipped provider against the mocked host API in
/// `mocks.luau` and asserts on the state and host calls it produces.
#[test]
fn bundled_providers_pass_their_mocked_host_checks() {
    const FIXTURES: &str = "tests/fixtures/provider-checks";
    for (provider, check) in [
        ("networkmanager-network", "network-ssid-bytes"),
        ("nmcli-network-details", "network-ssid-bytes"),
        ("nmcli-network-details", "network-ipv4"),
        ("hyprland-display", "display-colour-preset"),
        ("hypridle-idle", "idle-missing-daemon"),
        ("xdg-default-apps", "default-apps-listing"),
        ("local-tasks", "tasks-long-title"),
        ("local-tasks", "task-records"),
        ("ics-calendar", "calendar-times"),
        ("mpris-media", "media-seek-sample"),
        ("cava-visualizer", "visualizer-restarts"),
        ("pipewire-audio", "audio-volume-limit"),
        ("pulseaudio-audio", "audio-volume-limit"),
        ("bluetoothctl-bluetooth", "bluetooth-scan-start"),
        ("bluetoothctl-bluetooth", "bluetooth-bus-read"),
        ("bluetoothctl-bluetooth", "bluetooth-rename"),
        ("hyprland-apps", "apps-window-events"),
        ("hyprland-wm", "wm-window-list"),
        ("hypridle-idle", "idle-caffeine-field"),
        ("hypridle-idle", "idle-caffeine-native"),
        ("hyprland-apps", "hyprland-stream-reopens"),
        ("hyprland-wm", "hyprland-stream-reopens"),
        ("hyprland-input", "hyprland-stream-reopens"),
        ("hyprland-display", "hyprland-stream-reopens"),
        ("hyprland-display", "display-hotplug-stream-reopens"),
        ("upower-power", "monitor-reopens"),
        ("power-profiles-daemon", "monitor-reopens"),
        ("pulseaudio-audio", "pulse-reconnect"),
        ("open-meteo-weather", "weather-start"),
        ("sysfs-hardware", "first-poll-after-start"),
        ("wpctl-audio-devices", "first-poll-after-start"),
        ("hyprland-apps", "first-poll-event-sources"),
        ("hyprland-display", "first-poll-event-sources"),
        ("hyprland-input", "first-poll-event-sources"),
        ("hyprland-surface-geometry", "first-poll-event-sources"),
        ("power-profiles-daemon", "first-poll-event-sources"),
        ("timedatectl-time", "first-poll-event-sources"),
        ("wallpaper-directory", "first-poll-event-sources"),
        ("wpctl-audio-devices", "audio-routes"),
        ("wpctl-audio-devices", "privacy-activity"),
        ("device-info", "device-hostname"),
        ("proc-system", "system-first-sample"),
        ("coinbase-quotes", "quotes-states"),
        ("modern-insights", "insights-lines"),
        ("pipewire-sounds", "sound-cues"),
    ] {
        // One chunk: Luau may cache `mesh` and `os` lookups across chunks, which
        // would hide functions a check replaces.
        let source = [
            format!("{FIXTURES}/mocks.luau"),
            format!("../../../../modules/backend/{provider}/src/main.luau"),
            format!("{FIXTURES}/{check}.luau"),
        ]
        .map(|path| bundled_backend_script(&path))
        .join("\n");
        mlua::Lua::new()
            .load(source)
            .exec()
            .unwrap_or_else(|error| panic!("{provider} {check}: {error}"));
    }
}

#[test]
fn health_reports_queue_only_changes_and_keep_the_newest() {
    let mut ctx = BackendScriptContext::new("@test/backend");
    ctx.load_script(
        r#"
polls = 0
function start(self)
end

function on_poll(self)
    polls += 1
    if polls < 3 then
        mesh.diagnostics.unavailable("superseded before it is drained")
        mesh.diagnostics.degraded("playerctl is not installed", {
            fix_suggestion = "Install playerctl",
            features = { "seek" },
        })
    else
        mesh.diagnostics.healthy()
    end
end
"#,
    )
    .unwrap();

    ctx.run_poll().unwrap();
    let events = ctx.drain_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].name, crate::HEALTH_REPORT_EVENT);
    assert_eq!(
        events[0].payload,
        serde_json::json!({
            "module_id": "@test/backend",
            "state": "degraded",
            "reason": "playerctl is not installed",
            "fix_suggestion": "Install playerctl",
            "degraded_features": ["seek"],
            "recoverable": true,
        })
    );

    ctx.run_poll().unwrap();
    assert!(ctx.drain_events().is_empty(), "an unchanged report is not sent again");

    ctx.run_poll().unwrap();
    let events = ctx.drain_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].payload["state"], "healthy");
    assert_eq!(events[0].payload["reason"], serde_json::Value::Null);
}

#[test]
fn health_reports_reject_malformed_calls() {
    for call in [
        "mesh.diagnostics.degraded()",
        "mesh.diagnostics.unavailable('  ')",
        "mesh.diagnostics.healthy('fine')",
        "mesh.diagnostics.degraded('x', { fix = 'y' })",
        "mesh.diagnostics.degraded('x', { features = 'seek' })",
    ] {
        let mut ctx = BackendScriptContext::new("@test/backend");
        ctx.load_script(&format!(
            "function start(self)\nend\nfunction on_poll(self)\n{call}\nend"
        ))
        .unwrap();
        assert!(ctx.run_poll().is_err(), "{call} must be rejected");
        assert!(ctx.drain_events().is_empty());
    }
}

#[test]
fn bundled_pipewire_backend_reports_a_silent_daemon_and_a_missing_monitor() {
    let script = bundled_backend_script("../../../../modules/backend/pipewire-audio/src/main.luau");
    let mut ctx = BackendScriptContext::new("@mesh/pipewire-audio");
    ctx.load_script(&script).unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(
            r#"
daemon_up = false
mesh.exec_stream = function() return false end
mesh.exec = function(_program, _args)
    if daemon_up then
        return { success = true, stdout = "Volume: 0.50", stderr = "", code = 0 }
    end
    return { success = false, stdout = "", stderr = "Could not connect to PipeWire", code = 1 }
end
"#,
        )
        .exec()
        .unwrap();
    let report = |ctx: &mut BackendScriptContext| {
        ctx.drain_events()
            .into_iter()
            .rev()
            .find(|event| event.name == crate::HEALTH_REPORT_EVENT)
            .map(|event| event.payload)
    };

    ctx.call_init().unwrap();
    ctx.run_poll().unwrap();
    let payload = report(&mut ctx).expect("a silent daemon is reported");
    assert_eq!(payload["state"], "unavailable");
    assert_eq!(payload["reason"], "PipeWire did not answer wpctl");
    assert!(payload["fix_suggestion"].as_str().unwrap().contains("systemctl --user start"));

    ctx.run_poll().unwrap();
    assert!(report(&mut ctx).is_none(), "the same state is not reported twice");

    ctx.ensure_lua().unwrap().load("daemon_up = true").exec().unwrap();
    ctx.run_poll().unwrap();
    let payload = report(&mut ctx).expect("the daemon's return is reported");
    assert_eq!(payload["state"], "degraded");
    assert_eq!(payload["degraded_features"], serde_json::json!(["live-updates"]));
}

#[test]
fn quotes_provider_snapshots_satisfy_the_quotes_contract() {
    let (settings, updates) =
        tokio::sync::watch::channel(serde_json::json!({"enabled": true, "name": "Bitcoin"}));
    let mut ctx = BackendScriptContext::new_with_live_settings_and_capabilities(
        "@mesh/coinbase-quotes",
        updates,
        mesh_core_capability::CapabilitySet::default(),
    );
    ctx.load_script(&bundled_backend_script(
        "../../../../modules/backend/coinbase-quotes/src/main.luau",
    ))
    .unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(
            r#"
        reply = nil
        mesh.http_request = function(request)
            return reply or { success = false, status = 0, error = "unreachable" }
        end
        function serve_candles()
            local hour = os.time() - os.time() % 3600
            local rows = {}
            for index = 0, 29 do
                rows[#rows + 1] = string.format("[%d,1,2,3,%d.5,9]", hour - index * 3600, 200 - index)
            end
            reply = { success = true, status = 200, body = "[" .. table.concat(rows, ",") .. "]" }
        end
    "#,
        )
        .exec()
        .unwrap();
    let manifest: serde_json::Value = serde_json::from_str(&bundled_backend_script(
        "../../../../modules/interfaces/quotes/module.json",
    ))
    .unwrap();
    let interface = &manifest["mesh"]["interface"];
    let contract = mesh_core_service::contract::parse_compiled_contract(
        "mesh.quotes",
        interface["version"].as_str().unwrap(),
        &interface["contract"],
    )
    .unwrap();
    // An empty Luau table has no array shape until the contract normalizes it.
    let no_quotes = |state: &serde_json::Value| match &state["quotes"] {
        serde_json::Value::Array(list) => list.is_empty(),
        serde_json::Value::Object(map) => map.is_empty(),
        _ => false,
    };
    let valid = |state: &serde_json::Value| {
        assert_eq!(contract.state_warnings(state), Vec::<String>::new());
    };

    let loading = ctx.call_init().unwrap().unwrap();
    assert_eq!(loading["status"], "loading");
    valid(&loading);

    let offline = ctx.run_poll().unwrap().unwrap();
    assert_eq!(offline["status"], "offline");
    assert_eq!(offline["error"], "offline");
    assert!(no_quotes(&offline));
    valid(&offline);

    // A changed setting makes the next poll due without waiting out the retry.
    ctx.ensure_lua()
        .unwrap()
        .load("serve_candles()")
        .exec()
        .unwrap();
    settings.send_replace(serde_json::json!({"enabled": true}));
    let ready = ctx.run_poll().unwrap().unwrap();
    assert_eq!(ready["status"], "ready");
    assert!(ready.get("error").is_none());
    let quote = &ready["quotes"][0];
    assert_eq!(quote["instrument"], "BTC-USD");
    assert_eq!(quote["currency"], "USD");
    assert_eq!(quote["price"], 200.5);
    assert_eq!(quote["change"], 24.0);
    assert_eq!(quote["window_seconds"], 86400);
    assert_eq!(quote["samples"].as_array().unwrap().len(), 25);
    assert!(quote.get("name").is_none());
    valid(&ready);

    ctx.ensure_lua()
        .unwrap()
        .load("reply = { success = true, status = 200, body = '[[1,2' }")
        .exec()
        .unwrap();
    settings.send_replace(serde_json::json!({"enabled": true, "interval_minutes": 9}));
    let stale = ctx.run_poll().unwrap().unwrap();
    assert_eq!(stale["status"], "stale");
    assert_eq!(stale["error"], "invalid_response");
    assert_eq!(stale["quotes"][0]["price"], 200.5);
    valid(&stale);

    settings.send_replace(serde_json::json!({"enabled": false}));
    let off = ctx.run_poll().unwrap().unwrap();
    assert_eq!(off["status"], "off");
    assert!(no_quotes(&off));
    valid(&off);
}

#[test]
fn service_observations_reach_the_script_and_publish_its_state() {
    use std::sync::Arc;
    let mut ctx = BackendScriptContext::new("@test/observer");
    ctx.load_script(
        r#"
state = { seen = {} }
function start(self) end
function on_service_event(self, event)
    local seen = table.clone(state.seen)
    seen[#seen + 1] = if event.type == "state"
        then `{event.interface} {event.state.level} {event.baseline}`
        else `{event.interface} {event.name} {event.payload.id}`
    state = { seen = seen }
end
"#,
    )
    .unwrap();
    ctx.call_init().unwrap();
    ctx.run_service_observation(ServiceObservation::State {
        interface: "mesh.power".into(),
        state: Arc::new(serde_json::json!({ "level": 5 })),
        baseline: true,
    })
    .unwrap();
    let state = ctx
        .run_service_observation(ServiceObservation::Event {
            interface: "mesh.notifications".into(),
            name: "PopupShown".into(),
            payload: serde_json::json!({ "id": 7 }),
        })
        .unwrap()
        .unwrap();
    assert_eq!(
        state["seen"],
        serde_json::json!(["mesh.power 5 true", "mesh.notifications PopupShown 7"])
    );
}

#[test]
fn sound_files_are_checked_only_for_sound_theme_readers() {
    let root = temp_storage_root("sound-check");
    std::fs::create_dir_all(&root).unwrap();
    let (sound, text) = (root.join("ping.oga"), root.join("notes.oga"));
    std::fs::write(&sound, b"OggS rest").unwrap();
    std::fs::write(&text, b"not a sound").unwrap();
    let script = r#"
state = {}
function start(self)
    local granted, check = pcall(function() return mesh.check_sound_file end)
    state = { granted = granted }
    if granted then
        state.sound = check(mesh.config().sound) ~= nil
        state.text = check(mesh.config().text) ~= nil
        state.relative = check("ping.oga") ~= nil
    end
end
"#;
    let run = |ids: &[&str]| {
        let (_settings, updates) = tokio::sync::watch::channel(
            serde_json::json!({ "sound": sound, "text": text }),
        );
        let mut ctx = BackendScriptContext::new_with_live_settings_and_capabilities(
            "@test/sounds",
            updates,
            mesh_core_capability::CapabilitySet::from_ids(ids.iter().map(|id| id.to_string())),
        );
        ctx.load_script(script).unwrap();
        ctx.call_init().unwrap().unwrap()
    };
    assert_eq!(run(&[])["granted"], false);
    let state = run(&["sound-theme.read"]);
    assert_eq!(
        (&state["sound"], &state["text"], &state["relative"]),
        (&true.into(), &false.into(), &false.into())
    );
    std::fs::remove_dir_all(&root).unwrap();
}

/// Grants of a shipped manifest, with `program` replaced by a stand-in.
fn shipped_grants(module: &str, program: &str, replacement: &str) -> Vec<String> {
    let manifest: serde_json::Value = serde_json::from_str(&bundled_backend_script(&format!(
        "../../../../modules/backend/{module}/module.json"
    )))
    .unwrap();
    let uses = &manifest["mesh"]["uses"];
    ["capabilities", "optionalCapabilities"]
        .into_iter()
        .flat_map(|list| uses[list].as_array().unwrap())
        .map(|grant| {
            let grant = grant.as_str().unwrap();
            ["exec.argv", "exec.stdin"]
                .into_iter()
                .find_map(|kind| {
                    let rest = grant.strip_prefix(&format!("{kind}:{program}:"))?;
                    Some(format!("{kind}:{replacement}:{rest}"))
                })
                .unwrap_or_else(|| grant.to_owned())
        })
        .collect()
}

#[test]
fn wifi_passphrases_reach_nmcli_through_its_input_and_never_its_arguments() {
    use std::os::unix::fs::PermissionsExt;
    let root = temp_storage_root("nmcli-secrets");
    std::fs::create_dir_all(&root).unwrap();
    let fake = root.join("nmcli");
    let log = root.join("log");
    std::fs::write(
        &fake,
        format!(
            r#"#!/bin/sh
log={}
printf 'ARGS' >>"$log"; printf ' %s' "$@" >>"$log"; echo >>"$log"
case "$*" in
  *passwd-file*|--ask*) IFS= read -r secret; printf 'INPUT %s\n' "$secret" >>"$log"
    echo "Error: bad secret $secret" >&2; exit 4 ;;
  *"device status") echo "wlan0:wifi:connected" ;;
  *"connection show") printf 'MESH Hotspot:u1:802-11-wireless:no:yes\nHome:u2:802-11-wireless:yes:no\n' ;;
  *"device show"*) echo "GENERAL.CONNECTION:MESH Hotspot" ;;
esac
"#,
            log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let fake = fake.to_str().unwrap();
    let source = bundled_backend_script(
        "../../../../modules/backend/nmcli-network-details/src/main.luau",
    )
    .replace("\"nmcli\"", &format!("\"{fake}\""));
    let load = |grants: Vec<String>| {
        let mut ctx = BackendScriptContext::new_with_capabilities("@mesh/nmcli-network-details", grants);
        ctx.load_script(&source).unwrap();
        ctx.ensure_lua()
            .unwrap()
            .load(
                "mesh.dbus_call = function() return { success = false } end\n\
                 mesh.dbus_subscribe = function() return nil end",
            )
            .exec()
            .unwrap();
        ctx.call_init().unwrap();
        while ctx.start_pending() {
            std::thread::sleep(std::time::Duration::from_millis(2));
            ctx.run_due_tasks(std::time::Instant::now());
        }
        ctx
    };
    let secret = "pa ss\\w:örd";
    let hotspot_secret = " p\\ss: word9";
    let connect = serde_json::json!({ "ssid": "Cafe", "password": secret });
    let hotspot =
        serde_json::json!({ "enabled": true, "ssid": "Mine", "password": hotspot_secret });

    let grants = shipped_grants("nmcli-network-details", "nmcli", fake);
    let mut ctx = load(grants.clone());
    let connected = settled_command(&mut ctx, "connect", &connect);
    let shared = settled_command(&mut ctx, "set_hotspot", &hotspot);
    let log_text = std::fs::read_to_string(&log).unwrap();
    for line in log_text.lines().filter(|line| line.starts_with("ARGS")) {
        assert!(!line.contains("pa ss") && !line.contains("word9"), "{line}");
    }
    assert!(log_text.contains(&format!("ARGS --ask device wifi connect Cafe\nINPUT {secret}\n")), "{log_text}");
    assert!(log_text.contains(
        "ARGS connection up id MESH Hotspot passwd-file /dev/stdin\n\
         INPUT 802-11-wireless-security.psk:\\040p\\134ss\\072\\040word9\n"
    ), "{log_text}");
    assert_eq!(connected.result["ok"], false);
    for result in [&connected.result, &shared.result] {
        let text = result.to_string();
        assert!(!text.contains("pa ss") && !text.contains("word9"), "{text}");
        assert_eq!(result["error"], "nmcli failed with code 4");
    }
    let state: (bool, String, i64) = ctx
        .ensure_lua()
        .unwrap()
        .load("return state.hotspot_active, state.connection.kind, #state.saved")
        .eval()
        .unwrap();
    assert_eq!(state, (true, "none".into(), 1));

    // An installation that approved only the older grants keeps working.
    std::fs::write(&log, "").unwrap();
    let older: Vec<String> = grants
        .into_iter()
        .filter(|grant| !grant.starts_with("exec.stdin:"))
        .collect();
    let mut ctx = load(older.clone());
    settled_command(&mut ctx, "connect", &connect);
    settled_command(&mut ctx, "set_hotspot", &hotspot);
    let log_text = std::fs::read_to_string(&log).unwrap();
    assert!(log_text.contains(&format!("ARGS device wifi connect Cafe password {secret}\n")), "{log_text}");
    assert!(log_text.contains(&format!(
        "ARGS device wifi hotspot ifname wlan0 ssid Mine password {hotspot_secret}\n"
    )), "{log_text}");

    std::fs::write(&log, "").unwrap();
    let unapproved = older
        .into_iter()
        .filter(|grant| !grant.contains("\"password\""))
        .collect();
    let mut ctx = load(unapproved);
    for (command, payload) in [("connect", &connect), ("set_hotspot", &hotspot)] {
        let outcome = settled_command(&mut ctx, command, payload);
        assert!(outcome.result["error"].as_str().unwrap().contains("not permitted"));
    }
    let log_text = std::fs::read_to_string(&log).unwrap();
    assert!(!log_text.contains("Cafe") && !log_text.contains("delete"), "{log_text}");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn exec_input_needs_its_own_grant() {
    let script = "function start() end\nfunction on_poll()\n\
        local ok = mesh.exec('cat', {}, { stdin = 'a\\0b' })\n\
        mesh.service.emit({ ok = ok.success, stdout = ok.stdout, stderr = ok.stderr,\n\
          can = mesh.service.can_exec('cat', {}, { stdin = 'x' }) })\nend";
    let run = |grant: &str| {
        let mut ctx =
            BackendScriptContext::new_with_capabilities("@test/backend", [grant.to_string()]);
        ctx.load_script(script).unwrap();
        settled_poll(&mut ctx).clone()
    };
    let denied = run("exec.argv:cat:[]");
    assert_eq!(denied["ok"], false);
    assert_eq!(denied["can"], false);
    assert!(denied["stderr"].as_str().unwrap().contains("exec.stdin:"));
    let granted = run("exec.stdin:cat:[]");
    assert_eq!(granted["ok"], true);
    assert_eq!(granted["can"], true);
    assert_eq!(granted["stdout"], "a\0b");
}

#[test]
fn clipboard_history_expires_and_copies_back_through_a_pipe() {
    use serde_json::json;
    let mut ctx =
        BackendScriptContext::new_with_settings("@mesh/wl-clipboard-history", json!({"expire_minutes": 5}));
    let source = bundled_backend_script(
        "../../../../modules/backend/wl-clipboard-history/src/main.luau",
    );
    ctx.load_script(&format!(
        "local os = {{ time = function() return mesh.fixture_time() end }}\n{source}\n\
         function on_command_deliver(self)\n\
             on_stream_event(self, {{ type = 'line', stream = {{ id = 1 }}, line = mesh.service.payload().line }})\n\
             return {{ ok = true }}\nend"
    ))
    .unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(
            "clock = 1000\n\
             mesh.fixture_time = function() return clock end\n\
             mesh.exec_stream = function() return { id = 1 } end\n\
             mesh.service.can_exec = function(_, _, options) return options ~= nil and options.stdin == true end\n\
             mesh.exec = function(program, args, options)\n\
                 copied = program .. ' ' .. table.concat(args, ' ') .. ' <' .. options.stdin .. '>'\n\
                 return { success = true }\nend",
        )
        .exec()
        .unwrap();
    ctx.call_init().unwrap();
    ctx.run_command_finished("deliver", &json!({"line": "736563726574"})).unwrap();
    ctx.run_command_finished("copy", &json!({"id": "1"})).unwrap();
    let copied: String = ctx.ensure_lua().unwrap().globals().get("copied").unwrap();
    assert_eq!(copied, "wl-copy --type text/plain <secret>");
    ctx.ensure_lua()
        .unwrap()
        .load(
            "mesh.service.can_exec = function(_, _, options) return options == nil end\n\
             mesh.exec = function(program, args) copied = program .. ' ' .. args[4]; return { success = true } end",
        )
        .exec()
        .unwrap();
    ctx.run_command_finished("copy", &json!({"id": "1"})).unwrap();
    let copied: String = ctx.ensure_lua().unwrap().globals().get("copied").unwrap();
    assert_eq!(copied, "sh secret", "only the older grant is approved");

    let entries = |ctx: &mut BackendScriptContext, now: i64| {
        let lua = ctx.ensure_lua().unwrap();
        lua.globals().set("clock", now).unwrap();
        ctx.run_poll().unwrap();
        ctx.ensure_lua()
            .unwrap()
            .load("return #state.entries")
            .eval::<usize>()
            .unwrap()
    };
    assert_eq!(entries(&mut ctx, 1299), 1);
    assert_eq!(entries(&mut ctx, 1300), 0);
}

#[tokio::test]
async fn process_observation_requires_an_exact_grant_and_returns_only_pid_data() {
    let exe = std::env::current_exe().unwrap();
    let name = exe.file_name().unwrap().to_str().unwrap();
    let pid = std::process::id();
    let mut ctx = BackendScriptContext::new_with_capabilities(
        "@test/process-observation",
        [format!("process.observe:{name}")],
    );
    ctx.load_script(&format!(
        r#"
state = {{}}
function start(self)
    assert(mesh.processes("another-program") == false)
    assert(mesh.watch_process("another-program", {pid}) == false)
    local result = mesh.processes("{name}")
    assert(table.find(result.pids, {pid}))
    assert(type(result.truncated) == "boolean")
    state.ok = true
end
"#
    )).unwrap();
    let mut state = ctx.call_init().unwrap();
    if ctx.start_pending() {
        let run = settle(&mut ctx).await;
        assert!(matches!(run.start, Some(Ok(()))), "{run:?}");
        state = run.state;
    }
    assert_eq!(state.unwrap()["ok"], true);
}

#[test]
fn bundled_recorder_observes_external_exits_without_helper_processes() {
    let mut ctx = BackendScriptContext::new("@mesh/wf-recorder");
    ctx.load_script(&bundled_backend_script(
        "../../../../modules/backend/wf-recorder/src/main.luau",
    ))
    .unwrap();
    let lua = ctx.ensure_lua().unwrap().clone();
    lua.load(
        r#"
local current = 73
mesh.processes = function(name)
    assert(name == "wf-recorder")
    return { pids = {current}, truncated = false }
end
mesh.watch_process = function(name, pid)
    assert(name == "wf-recorder" and pid == 73)
    return { id = 6 }
end
mesh.exec = function(program)
    assert(program == "sh", "unexpected process lookup")
    return { success = true, stdout = "" }
end
function external_exit()
    current = nil
    on_stream_event({}, { type = "exited", stream = { id = 6 }, success = true })
end
"#,
    )
    .exec()
    .unwrap();
    let state = ctx.call_init().unwrap().unwrap();
    assert_eq!(state["recording"], true);
    lua.globals().get::<Function>("external_exit").unwrap().call::<()>(()).unwrap();
    let state = ctx.take_service_state_snapshot().unwrap().unwrap();
    assert_eq!(state["recording"], false);
    assert_eq!(state["started_at"], 0);
}

#[test]
fn backend_job_cancellation_discards_suspended_publications() {
    let mut ctx = BackendScriptContext::new("@test/job-cancellation");
    ctx.load_script(
        r#"
local job
function start(self)
    job = task.job(function(report)
        mesh.service.emit({ unpublished = true })
        report(0.5, "waiting")
        task.sleep(0)
        error("cancelled job resumed")
    end)
    task.delay(0, function()
        local snapshot = job:poll()
        assert(snapshot.status == "running" and snapshot.progress == 0.5)
        assert(job:cancel())
        assert(job:poll().status == "cancelled")
    end)
end
"#,
    )
    .unwrap();
    ctx.call_init().unwrap();
    let run = ctx.run_due_tasks(std::time::Instant::now() + std::time::Duration::from_secs(1));
    assert!(run.errors.is_empty(), "{run:?}");
    assert!(run.state.is_none());
    assert_eq!(ctx.pending_task_count(), 0);
}

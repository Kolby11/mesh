use super::super::*;
use super::common::*;
use mesh_core_capability::CapabilitySet;
use mesh_core_elements::VariableStore;

#[test]
fn interface_event_proxy_is_subscription_only() {
    let caps = CapabilitySet::from_ids(["service.audio.read"]);
    let mut ctx = ScriptContext::new("@mesh/test", caps).unwrap();
    ctx.set_interface_catalog(audio_catalog());
    ctx.load_script(
        r#"
seen_level = 0

function init()
    local audio = require("mesh.audio@>=1.0")
    assert(audio.events.VolumeChanged.emit == nil)
    assert(audio.events.VolumeChanged.fire == nil)
    audio.events.VolumeChanged:subscribe(function(event)
        seen_level = event.level
    end)
end
"#,
    )
    .unwrap();

    ctx.call_init().unwrap();
    ctx.emit_interface_event(
        "audio",
        "VolumeChanged",
        &serde_json::json!({ "level": 88 }),
    )
    .unwrap();

    assert_eq!(ctx.state.get("seen_level"), Some(serde_json::json!(88)));
}

#[test]
fn publishing_a_service_method_as_an_event_names_the_proxy_call() {
    let caps = CapabilitySet::from_ids(["service.audio.control"]);
    let mut ctx = ScriptContext::new("@mesh/test", caps).unwrap();
    ctx.set_interface_catalog(audio_catalog());
    ctx.load_script(
        r#"
function publish()
    mesh.events.publish("mesh.audio.set_volume", {
        device_id = "default",
        percent = 55
    })
end
"#,
    )
    .unwrap();
    let error = ctx.call_handler("publish", &[]).unwrap_err().to_string();
    assert!(
        error.contains(r#"call `require("mesh.audio").set_volume(...)` instead"#),
        "{error}"
    );
    assert!(ctx.drain_published_events().is_empty());

    let mut ctx = ScriptContext::new("@mesh/test", CapabilitySet::default()).unwrap();
    ctx.set_interface_catalog(audio_catalog());
    ctx.load_script(
        r#"
function publish()
    mesh.events.publish("mesh.audio.not_declared", {})
end
"#,
    )
    .unwrap();
    assert!(ctx.call_handler("publish", &[]).is_err());
    assert!(ctx.drain_published_events().is_empty());
}

#[test]
fn interface_event_proxy_receives_host_delivered_event() {
    let caps = CapabilitySet::from_ids(["service.audio.read"]);
    let mut ctx = ScriptContext::new("@mesh/test", caps).unwrap();
    ctx.set_interface_catalog(audio_catalog());
    ctx.load_script(
        r#"
seen_level = 0
seen_device = ""

function init()
    local audio = require("mesh.audio@>=1.0")
    audio.events.VolumeChanged:subscribe(function(event)
        seen_level = event.level
        seen_device = event.device_id
    end)
end
"#,
    )
    .unwrap();

    ctx.call_init().unwrap();
    ctx.emit_interface_event(
        "audio",
        "VolumeChanged",
        &serde_json::json!({ "device_id": "default", "level": 42 }),
    )
    .unwrap();

    assert_eq!(ctx.state.get("seen_level"), Some(serde_json::json!(42)));
    assert_eq!(
        ctx.state.get("seen_device"),
        Some(serde_json::json!("default"))
    );
}

#[test]
fn event_only_subscription_cannot_read_service_state() {
    let caps = CapabilitySet::from_ids(["service.audio.events"]);
    let mut ctx = ScriptContext::new("@mesh/event-only", caps).unwrap();
    ctx.set_interface_catalog(event_only_audio_catalog());
    ctx.load_script(
        r#"
seen_level = 0
seen_percent = -1

function init()
    local audio = require("mesh.audio@>=1.0")
    audio.events.VolumeChanged:subscribe(function(event)
        seen_level = event.level
        seen_percent = audio.percent or -1
    end)
end
"#,
    )
    .unwrap();

    assert!(ctx.can_subscribe_service_event("mesh.audio", "VolumeChanged"));
    assert!(!ctx.can_read_service_interface("mesh.audio"));
    ctx.call_init().unwrap();
    ctx.apply_service_payload("audio", &serde_json::json!({ "percent": 73 }));
    assert_eq!(ctx.service_context_generation(), 0);

    ctx.emit_interface_event(
        "audio",
        "VolumeChanged",
        &serde_json::json!({ "device_id": "default", "level": 42 }),
    )
    .unwrap();

    assert_eq!(ctx.state.get("seen_level"), Some(serde_json::json!(42)));
    assert_eq!(ctx.state.get("seen_percent"), Some(serde_json::json!(-1)));
}

#[test]
fn interface_named_event_channel_subscribes_with_on_alias() {
    let caps = CapabilitySet::from_ids(["service.audio.read"]);
    let mut ctx = ScriptContext::new("@mesh/test", caps).unwrap();
    ctx.set_interface_catalog(audio_catalog());
    ctx.load_script(
        r#"
seen_level = 0

function init()
    local audio = require("mesh.audio@>=1.0")
    audio.VolumeChanged:on(function(event)
        seen_level = event.level
    end)
end
"#,
    )
    .unwrap();

    ctx.call_init().unwrap();
    ctx.emit_interface_event(
        "audio",
        "VolumeChanged",
        &serde_json::json!({ "level": 91 }),
    )
    .unwrap();

    assert_eq!(ctx.state.get("seen_level"), Some(serde_json::json!(91)));
}

#[test]
fn interface_event_subscription_registry_tracks_subscribe_and_unsubscribe() {
    let caps = CapabilitySet::from_ids(["service.audio.read"]);
    let mut ctx = ScriptContext::new("@mesh/test", caps).unwrap();
    ctx.set_interface_catalog(audio_catalog());
    ctx.load_script(
        r#"
function init()
    local audio = require("mesh.audio@>=1.0")
    unsubscribe = audio.events.VolumeChanged:subscribe(function(_event) end)
end
"#,
    )
    .unwrap();

    let revision = crate::service_observation_revision();
    ctx.call_init().unwrap();
    assert_ne!(revision, crate::service_observation_revision());
    assert!(ctx.is_subscribed_to_interface_event("audio", "VolumeChanged"));
    assert!(ctx.has_interface_event_subscription_for_service("audio"));

    let revision = crate::service_observation_revision();
    ctx.call_handler("unsubscribe", &[]).unwrap();
    assert_ne!(revision, crate::service_observation_revision());
    assert!(!ctx.is_subscribed_to_interface_event("audio", "VolumeChanged"));
    assert!(!ctx.has_interface_event_subscription_for_service("audio"));
}

#[test]
fn interface_event_subscription_registry_clears_on_reload() {
    let caps = CapabilitySet::from_ids(["service.audio.read"]);
    let mut ctx = ScriptContext::new("@mesh/test", caps).unwrap();
    ctx.set_interface_catalog(audio_catalog());
    ctx.load_script(
        r#"
function init()
    local audio = require("mesh.audio@>=1.0")
    audio.events.VolumeChanged:subscribe(function(_event) end)
end
"#,
    )
    .unwrap();

    ctx.call_init().unwrap();
    assert!(ctx.has_interface_event_subscription_for_service("audio"));

    ctx.load_script("function init() end").unwrap();
    assert!(!ctx.has_interface_event_subscription_for_service("audio"));
}

#[test]
fn self_named_event_channel_supports_on_and_fire() {
    let caps = CapabilitySet::default();
    let mut ctx = ScriptContext::new("@mesh/test", caps).unwrap();
    ctx.load_script(
        r#"
changed_count = 0

function init(self)
    self.Changed:on(function(event)
        changed_count = changed_count + event.count
    end)
    self.Changed:fire({ count = 2 })
end
"#,
    )
    .unwrap();

    ctx.call_init().unwrap();

    assert_eq!(ctx.state.get("changed_count"), Some(serde_json::json!(2)));
}

#[test]
fn module_events_subscribe_emit_and_unsubscribe() {
    let caps = CapabilitySet::default();
    let mut ctx = ScriptContext::new("@mesh/test", caps).unwrap();
    ctx.load_script(
        r#"
activation_count = 0

function init()
    local unsubscribe = module.events.ItemActivated:subscribe(function(event)
        activation_count = activation_count + event.count
    end)
    module.events.ItemActivated:emit({ count = 1 })
    unsubscribe()
    module.events.ItemActivated:emit({ count = 1 })
end
"#,
    )
    .unwrap();

    ctx.call_init().unwrap();

    assert_eq!(
        ctx.state.get("activation_count"),
        Some(serde_json::json!(1))
    );
}

#[test]
fn module_event_unsubscribing_first_keeps_later_subscriber() {
    let mut ctx = ScriptContext::new("@mesh/test", CapabilitySet::default()).unwrap();
    ctx.load_script(
        r#"
first_count = 0
second_count = 0

function init()
    local unsubscribe = module.events.ItemActivated:subscribe(function()
        first_count = first_count + 1
    end)
    module.events.ItemActivated:subscribe(function()
        second_count = second_count + 1
    end)
    unsubscribe()
    module.events.ItemActivated:emit({})
end
"#,
    )
    .unwrap();

    ctx.call_init().unwrap();

    assert_eq!(ctx.state.get("first_count"), Some(serde_json::json!(0)));
    assert_eq!(ctx.state.get("second_count"), Some(serde_json::json!(1)));
}

#[test]
fn interface_event_unsubscribing_first_keeps_later_subscriber() {
    let caps = CapabilitySet::from_ids(["service.audio.read"]);
    let mut ctx = ScriptContext::new("@mesh/test", caps).unwrap();
    ctx.set_interface_catalog(audio_catalog());
    ctx.load_script(
        r#"
seen_level = 0

function init()
    local audio = require("mesh.audio@>=1.0")
    unsubscribe = audio.events.VolumeChanged:subscribe(function() end)
    audio.events.VolumeChanged:subscribe(function(event)
        seen_level = event.level
    end)
end
"#,
    )
    .unwrap();

    ctx.call_init().unwrap();
    ctx.call_handler("unsubscribe", &[]).unwrap();
    ctx.emit_interface_event(
        "audio",
        "VolumeChanged",
        &serde_json::json!({ "level": 42 }),
    )
    .unwrap();

    assert_eq!(ctx.state.get("seen_level"), Some(serde_json::json!(42)));
}

#[test]
fn interface_event_callback_failure_does_not_suppress_later_subscriber() {
    let caps = CapabilitySet::from_ids(["service.audio.read"]);
    let mut ctx = ScriptContext::new("@mesh/test", caps).unwrap();
    ctx.set_interface_catalog(audio_catalog());
    ctx.load_script(
        r#"
seen_level = 0

function init()
    local audio = require("mesh.audio@>=1.0")
    audio.events.VolumeChanged:subscribe(function()
        error("first subscriber failed")
    end)
    audio.events.VolumeChanged:subscribe(function(event)
        seen_level = event.level
    end)
end
"#,
    )
    .unwrap();

    ctx.call_init().unwrap();
    ctx.emit_interface_event(
        "audio",
        "VolumeChanged",
        &serde_json::json!({ "level": 42 }),
    )
    .unwrap();

    assert_eq!(ctx.state.get("seen_level"), Some(serde_json::json!(42)));
}

#[test]
fn dropping_a_context_releases_its_per_context_side_effect_budget() {
    let vm = SurfaceVm::new();
    let realm_budget = vm.policy().budget();
    let realm_before = realm_budget.aggregate_in_use();
    let context_budget = {
        let caps = CapabilitySet::from_ids(["service.audio.control"]);
        let mut ctx = ScriptContext::new("@mesh/test", caps).unwrap();
        ctx.attach_shared_vm(&vm);
        let budget = ctx.context_budget();
        ctx.set_interface_catalog(audio_catalog());
        ctx.load_script(
            r#"
function publish()
    require("mesh.audio").set_volume("default", 55)
end
"#,
        )
        .unwrap();
        ctx.call_handler("publish", &[]).unwrap();
        assert!(budget.aggregate_in_use() > 0);
        assert_eq!(realm_budget.aggregate_in_use(), realm_before);
        budget
    };
    assert_eq!(context_budget.aggregate_in_use(), 0);
    assert_eq!(realm_budget.aggregate_in_use(), realm_before);
}

#[test]
fn typed_module_events_check_every_field_and_deliver_an_immutable_copy() {
    let mut ctx = ScriptContext::new("@mesh/test", CapabilitySet::default()).unwrap();
    ctx.load_script(
        r#"
local selected = module.event("Selected", { id = "int", tags = "string[]", label = "string?" })
assert(module.events.Selected == selected)
assert(not pcall(module.event, "Selected", {}))
assert(not pcall(module.event, "Invalid", { value = "UnknownType" }))
assert(not pcall(module.event, "bad.name", {}))
calls = 0
function init()
    local off = selected:on(function(event)
        calls += 1
        immutable = not pcall(function() event.tags[1] = "changed" end)
        received = event.id
    end)
    assert(not pcall(selected.emit, selected, { id = 1 }))
    assert(not pcall(selected.emit, selected, { id = 1, tags = { "hi", 2 } }))
    assert(not pcall(selected.emit, selected, { id = 1, tags = {}, extra = true }))
    assert(not pcall(selected.emit, selected, { id = "1", tags = {} }))
    local original = { id = 2, tags = { "x" } }
    module.events.Selected:fire(original)
    original.tags[1] = "after"
    off()
    selected:emit({ id = 3, tags = {}, label = "ok" })
end
"#,
    )
    .unwrap();
    ctx.call_init().unwrap();
    assert_eq!(ctx.state.get("calls"), Some(serde_json::json!(1)));
    assert_eq!(ctx.state.get("received"), Some(serde_json::json!(2)));
    assert_eq!(ctx.state.get("immutable"), Some(serde_json::json!(true)));
}

#[test]
fn reload_and_failed_setup_expire_tasks_and_event_callbacks() {
    let mut ctx = ScriptContext::new("@mesh/test", CapabilitySet::default()).unwrap();
    let setup = r#"
local selected = module.event("Selected", { id = "int" })
selected:on(function() count += 1 end)
task.delay(0, function() error("expired task ran") end)
"#;
    ctx.load_script(setup).unwrap();
    assert_eq!(ctx.pending_task_count(), 1);
    let error = ctx.load_script(&format!("{setup}\nerror('abort')")).unwrap_err();
    assert!(error.to_string().contains("abort"), "{error}");
    assert_eq!(ctx.pending_task_count(), 0);
    ctx.load_script(
        r#"
count = 0
local selected = module.event("Selected", { id = "int" })
selected:on(function() count += 1 end)
selected:fire({id = 1})
"#,
    )
    .unwrap();
    assert_eq!(ctx.state.get("count"), Some(serde_json::json!(1)));
}

#[test]
fn delivery_before_subscription_does_not_create_an_untracked_channel() {
    let mut ctx = ScriptContext::new(
        "@mesh/test",
        CapabilitySet::from_ids(["service.audio.read"]),
    )
    .unwrap();
    ctx.set_interface_catalog(audio_catalog());
    ctx.load_script(
        r#"
function listen()
    local audio = require("mesh.audio@>=1.0")
    audio.VolumeChanged:on(function(event) level = event.level end)
end
"#,
    )
    .unwrap();
    ctx.emit_interface_event("audio", "VolumeChanged", &serde_json::json!({"level":2})).unwrap();
    ctx.call_handler("listen", &[]).unwrap();
    assert!(ctx.subscribed_interface_events()["audio"].contains("VolumeChanged"));
    ctx.emit_interface_event("audio", "VolumeChanged", &serde_json::json!({"level":3})).unwrap();
    assert_eq!(ctx.state.get("level"), Some(serde_json::json!(3)));
}

#[test]
fn dropping_a_context_releases_a_self_referencing_event_subscriber() {
    let lua = crate::pool::thread_vm();
    let weak = lua.create_table().unwrap();
    weak.set_metatable(Some(lua.create_table_from([("__mode", "v")]).unwrap())).unwrap();
    let mut ctx = ScriptContext::new("@mesh/test", CapabilitySet::default()).unwrap();
    ctx.load_script(
        r#"
marker = {}
local retained = marker
local channel = module.event("Changed", {})
channel:on(function() retained.channel = channel end)
"#,
    )
    .unwrap();
    weak.raw_set(1, ctx.environment_for_test().raw_get::<mlua::Table>("marker").unwrap()).unwrap();
    drop(ctx);
    crate::pool::collect_realm(&lua);
    assert!(weak.raw_get::<mlua::Value>(1).unwrap().is_nil());
}

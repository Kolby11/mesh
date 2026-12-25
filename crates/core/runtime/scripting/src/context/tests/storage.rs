use super::super::*;
use super::common::*;
use mesh_core_capability::CapabilitySet;
use mesh_core_elements::VariableStore;

#[test]
fn frontend_storage_flushes_on_unmount_and_loads_before_init() {
    let root = temp_storage_root("frontend-flush");
    let caps = CapabilitySet::default();
    let mut writer =
        ScriptContext::new_with_storage_root("@mesh/storage-lifecycle", caps.clone(), &root)
            .unwrap();
    writer
        .load_script(
            r#"
function init(self)
    self.storage.counter = 1
end

function render(self)
    self.storage.counter = 2
end

function unmount(self)
    self.storage.counter = 3
end
"#,
        )
        .unwrap();

    writer.call_init().unwrap();
    writer.call_render_lifecycle().unwrap();
    writer.call_handler("unmount", &[]).unwrap();

    let mut reader =
        ScriptContext::new_with_storage_root("@mesh/storage-lifecycle", caps, &root).unwrap();
    reader
        .load_script("function init(self)\nloaded = self.storage.counter\nend")
        .unwrap();
    reader.call_init().unwrap();
    assert_eq!(reader.state.get("loaded"), Some(serde_json::json!(3)));
}

#[test]
fn a_running_component_writes_changed_storage_to_disk() {
    let root = temp_storage_root("frontend-running");
    let caps = CapabilitySet::default();
    let mut writer =
        ScriptContext::new_with_storage_root("@mesh/storage-running", caps.clone(), &root).unwrap();
    writer
        .load_script("function jot() store.note = 'kept' end\nfunction init(self) store = self.storage end")
        .unwrap();
    writer.call_init().unwrap();
    writer.call_handler("jot", &[]).unwrap();

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let mut reader =
            ScriptContext::new_with_storage_root("@mesh/storage-running", caps.clone(), &root)
                .unwrap();
        reader
            .load_script("function init(self) loaded = self.storage.note end")
            .unwrap();
        reader.call_init().unwrap();
        if reader.state.get("loaded") == Some(serde_json::json!("kept")) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "storage was not written while the component runs"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(writer.drain_diagnostics().is_empty());
}

#[test]
fn storage_writes_that_cannot_be_kept_raise() {
    let caps = CapabilitySet::default();
    let mut ctx = ScriptContext::new("@mesh/storage-raise", caps).unwrap();
    ctx.load_script(
        r#"
function init(self)
    self.storage.note = "kept"
    value_ok, value_error = pcall(function() self.storage.note = "\xff" end)
    key_ok, key_error = pcall(function() self.storage[{}] = 1 end)
    value_error, key_error = tostring(value_error), tostring(key_error)
    note = self.storage.note
end
"#,
    )
    .unwrap();
    ctx.call_init().unwrap();
    let text = |name: &str| ctx.state.get(name).unwrap().as_str().unwrap().to_owned();
    assert_eq!(ctx.state.get("value_ok"), Some(serde_json::json!(false)));
    assert!(text("value_error").contains("unsupported storage value for key 'note'"));
    assert_eq!(ctx.state.get("key_ok"), Some(serde_json::json!(false)));
    assert!(text("key_error").contains("storage keys must be strings or numbers"));
    assert_eq!(text("note"), "kept");
}

#[test]
fn frontend_storage_flushes_when_unmount_hook_fails() {
    let root = temp_storage_root("frontend-flush-error");
    let caps = CapabilitySet::default();
    let mut writer =
        ScriptContext::new_with_storage_root("@mesh/storage-lifecycle-error", caps.clone(), &root)
            .unwrap();
    writer
        .load_script(
            r#"
function unmount(self)
    self.storage.counter = 7
    error("cleanup failed")
end
"#,
        )
        .unwrap();

    assert!(writer.call_handler("unmount", &[]).is_err());

    let mut reader =
        ScriptContext::new_with_storage_root("@mesh/storage-lifecycle-error", caps, &root).unwrap();
    reader
        .load_script("function init(self) loaded = self.storage.counter end")
        .unwrap();
    reader.call_init().unwrap();
    assert_eq!(reader.state.get("loaded"), Some(serde_json::json!(7)));
}

#[test]
fn frontend_storage_is_isolated_by_component_instance() {
    let root = temp_storage_root("frontend-instance-scope");
    let caps = CapabilitySet::default();
    let mut first = ScriptContext::new_with_storage_scope(
        "@mesh/module",
        "@mesh/component",
        "panel/first",
        caps.clone(),
        &root,
    )
    .unwrap();
    first
        .load_script("function unmount(self) self.storage.value = 'first' end")
        .unwrap();
    first.call_handler("unmount", &[]).unwrap();

    let mut second = ScriptContext::new_with_storage_scope(
        "@mesh/module",
        "@mesh/component",
        "panel/second",
        caps,
        &root,
    )
    .unwrap();
    second
        .load_script("function init(self) loaded = self.storage.value end")
        .unwrap();
    second.call_init().unwrap();

    assert_eq!(second.state.get("loaded"), None);
}

#[test]
fn frontend_storage_persistence_failure_is_diagnostic_and_keeps_memory_state() {
    let root = temp_storage_root("frontend-failure");
    std::fs::write(&root, "not a directory").unwrap();
    let caps = CapabilitySet::default();
    let mut ctx =
        ScriptContext::new_with_storage_root("@mesh/storage-failure", caps, &root).unwrap();
    ctx.load_script(
        r#"
function init(self)
    self.storage.value = "kept"
end

function render(self)
    latest = self.storage.value
end

function unmount(self)
end
"#,
    )
    .unwrap();

    ctx.call_init().unwrap();
    ctx.call_handler("unmount", &[]).unwrap();
    ctx.call_render_lifecycle().unwrap();

    assert_eq!(ctx.state.get("latest"), Some(serde_json::json!("kept")));
    let diagnostics = ctx.drain_diagnostics();
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.reason.contains("storage persistence failed"))
    );
}

#[test]
fn frontend_storage_render_reads_track_only_watched_key_writes() {
    let caps = CapabilitySet::default();
    let mut ctx = ScriptContext::new("@mesh/storage-watch", caps).unwrap();
    ctx.load_script(
        r#"
function render(self)
    rendered_theme = self.storage.theme
end

function set_watched()
    self.storage.theme = "dark"
end

function set_unwatched()
    self.storage.locale = "sk"
end
"#,
    )
    .unwrap();

    ctx.state_mut().clear_dirty();
    ctx.call_render_lifecycle().unwrap();
    assert!(ctx.tracked_storage_keys().contains("theme"));

    ctx.state_mut().clear_dirty();
    ctx.call_handler("set_unwatched", &[]).unwrap();
    assert!(!ctx.state().is_dirty());

    ctx.call_handler("set_watched", &[]).unwrap();
    assert!(ctx.state().is_dirty());
}

use super::{BackendScriptContext, BackendStorage, temp_storage_root};
use crate::storage::{StorageManager, StorageScope};
use mesh_core_capability::CapabilitySet;
use serde_json::{Value, json};
use std::path::Path;
use std::time::{Duration, Instant};

const PROVIDER: &str = "@test/handoff";

fn generation(
    root: &Path,
    previous: Option<&BackendStorage>,
    source: &str,
) -> (BackendStorage, BackendScriptContext) {
    let (storage, session) = BackendStorage::prepare_in(PROVIDER, previous, root.into());
    let mut ctx = BackendScriptContext::new_with_storage_session(
        PROVIDER,
        tokio::sync::watch::channel(json!({})).1,
        CapabilitySet::default(),
        Some(session),
    );
    ctx.load_script(source).unwrap();
    ctx.call_init().unwrap();
    (storage, ctx)
}

fn persisted(root: &Path) -> crate::storage::ScopedStorage {
    StorageManager::new(root).open(StorageScope::backend(PROVIDER, PROVIDER, PROVIDER))
}

fn command(ctx: &mut BackendScriptContext, name: &str) {
    ctx.run_command_with_result(name, &Value::Null).unwrap();
}

#[tokio::test]
async fn replacement_sees_pending_edits_and_merges_the_outgoing_stop() {
    let root = temp_storage_root("handoff");
    let (active, mut old) = generation(
        &root,
        None,
        r#"
        function start(self) self.storage.saved = 1 end
        function on_command_edit(self)
            self.storage.saved = 2
            self.storage.obsolete = true
        end
        function stop(self) self.storage.final = self.storage.saved end
    "#,
    );
    active.commit();
    let now = Instant::now();
    old.flush_storage_when_due(now);
    command(&mut old, "edit");
    assert_eq!(
        old.flush_storage_when_due(now),
        Some(now + Duration::from_secs(5))
    );
    let (candidate, mut new) = generation(
        &root,
        Some(&active),
        r#"
        function start(self)
            self.storage.seen = self.storage.saved
            self.storage.obsolete = nil
        end
        function on_poll(self) state = self.storage:snapshot() end
    "#,
    );
    assert_eq!(new.storage.lock().unwrap().get("seen"), Some(&json!(2)));
    new.flush_storage_when_due(now + Duration::from_secs(10));
    assert_eq!(persisted(&root).snapshot(), json!({"saved":1}));
    candidate.commit();
    assert!(
        tokio::time::timeout(Duration::from_millis(5), new.finish_storage_handoff())
            .await
            .is_err()
    );
    old.call_stop_async().await.unwrap();
    drop(old);
    new.finish_storage_handoff().await;
    assert!(!active.can_handoff_to(PROVIDER));
    assert!(!candidate.can_handoff_to("@test/another-provider"));
    assert_eq!(
        new.run_poll().unwrap().unwrap().into_payload(),
        json!({"saved":2, "seen":2, "final":2})
    );
    new.flush_storage_when_due(now);
    assert_eq!(
        persisted(&root).snapshot(),
        json!({"saved":2, "seen":2, "final":2})
    );
    assert_eq!(persisted(&root).revision(), 3);
    assert!(new.drain_storage_diagnostics().is_empty());
    drop(new);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn discarded_candidate_cannot_persist_startup_or_teardown_edits() {
    let root = temp_storage_root("discard");
    let (active, mut old) = generation(
        &root,
        None,
        "function start(self) self.storage.saved = true end",
    );
    active.commit();
    assert!(old.flush_storage());
    let (candidate, mut discarded) = generation(
        &root,
        Some(&active),
        r#"
        function start(self) self.storage.saved = nil end
        function stop(self) self.storage.new = "discard" end
    "#,
    );
    assert!(!candidate.can_handoff_to(PROVIDER));
    assert!(!discarded.flush_storage());
    discarded.call_stop_async().await.unwrap();
    drop(discarded);
    assert_eq!(persisted(&root).snapshot(), json!({"saved":true}));
    assert_eq!(
        old.storage.lock().unwrap().snapshot(),
        json!({"saved":true})
    );
    assert_eq!(persisted(&root).revision(), 1);
    old.call_stop_async().await.unwrap();
    drop(old);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn concurrent_key_edits_preserve_the_active_write_and_report_the_conflict() {
    let root = temp_storage_root("concurrent");
    let (active, mut old) = generation(
        &root,
        None,
        r#"
        function start(self) self.storage.note = "original" end
        function on_command_edit(self) self.storage.note = "user" end
    "#,
    );
    active.commit();
    let (candidate, mut new) = generation(
        &root,
        Some(&active),
        r#"
        function start(self)
            self.storage.note = "candidate"
            self.storage.other = true
        end
    "#,
    );
    command(&mut old, "edit");
    candidate.commit();
    drop(old);
    new.finish_storage_handoff().await;
    assert!(new.flush_storage());
    assert_eq!(
        persisted(&root).snapshot(),
        json!({"note":"user","other":true})
    );
    let diagnostics = new.drain_storage_diagnostics();
    assert_eq!(diagnostics.len(), 1);
    assert!(diagnostics[0].contains("handoff conflict") && diagnostics[0].contains("note"));
    drop(new);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn foreign_writer_still_fails_the_disk_revision_check() {
    let root = temp_storage_root("foreign");
    let (active, old) = generation(&root, None, "function start(self) self.storage.a = 1 end");
    active.commit();
    assert!(old.flush_storage());
    let (candidate, mut new) = generation(
        &root,
        Some(&active),
        "function start(self) self.storage.a = 2 end",
    );
    let mut external = persisted(&root);
    external.set("a", json!(3));
    external.persist().unwrap();
    candidate.commit();
    drop(old);
    new.finish_storage_handoff().await;
    assert!(!new.flush_storage());
    assert!(
        new.drain_storage_diagnostics()
            .iter()
            .any(|message| message.contains("revision conflict"))
    );
    assert_eq!(persisted(&root).get("a"), Some(&json!(3)));
    drop(new);
    std::fs::remove_dir_all(root).unwrap();
}

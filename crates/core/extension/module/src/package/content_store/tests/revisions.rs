use super::{remove_snapshot_tree, temp_dir};
use crate::package::*;
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Fixture {
    root: PathBuf,
    config: PathBuf,
    graph: PathBuf,
    lock: PathBuf,
    store: ModuleStore,
}

impl Fixture {
    fn new() -> Self {
        let root = temp_dir("activation-evidence");
        let config = root.join("config");
        fs::create_dir_all(config.join("modules")).unwrap();
        let graph = config.join("module.json");
        fs::write(
            &graph,
            r#"{"mesh":{"schemaVersion":1,"modulesDir":"modules"}}"#,
        )
        .unwrap();
        let lock = config.join("mesh.lock");
        let store = ModuleStore::new(config.join(".mesh-store")).unwrap();
        Self {
            root,
            config,
            graph,
            lock,
            store,
        }
    }

    fn module(&self, name: &str) -> PathBuf {
        let path = self.root.join(name);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("module.json"), json!({"name":format!("@demo/{name}"),"version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"ui","entry":"main.mesh"}}).to_string()).unwrap();
        fs::write(path.join("main.mesh"), "<template><box/></template>").unwrap();
        path
    }

    fn transaction(&self, operation: PackageOperation) -> PackageTransaction {
        PackageTransaction::begin(&self.config, PackageOwner::Cli, operation).unwrap()
    }

    fn install(&self, source: &str) -> InstalledModuleGraph {
        let mut tx = self.transaction(PackageOperation::Install);
        let installed = tx
            .install_package(&self.graph, source, None, true, InstallApproval::default())
            .unwrap();
        tx.commit().unwrap();
        let committed = self.load();
        assert!(installed.graph.diff(&committed).is_empty());
        committed
    }

    fn load(&self) -> InstalledModuleGraph {
        load_authoring_snapshot(&self.graph).unwrap()
    }

    fn active(&self) -> ActivationSnapshot {
        self.store.active_snapshot().unwrap().unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        remove_snapshot_tree(&self.root);
    }
}

fn repository(path: &Path) -> String {
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .arg("-C")
            .arg(path)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    };
    git(&["init", "--quiet", "--initial-branch=main"]);
    git(&["add", "."]);
    git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.invalid",
        "commit",
        "--quiet",
        "-m",
        "module",
    ]);
    git(&["rev-parse", "HEAD"])
}

#[test]
fn discovery_reloads_the_published_generation_and_refuses_a_stale_pointer() {
    let f = Fixture::new();
    let first = f.module("first");
    let second = f.module("second");
    let side = f.module("side");
    fs::rename(side, f.config.join("modules/manual")).unwrap();
    f.install(first.to_str().unwrap());
    let both = f.install(second.to_str().unwrap());
    assert_eq!(f.active().generation, 2);
    assert_eq!(f.active().modules.len(), 2);
    for id in ["@demo/first", "@demo/second"] {
        assert!(
            both.module(id)
                .unwrap()
                .manifest_path
                .starts_with(f.store.root())
        );
    }
    assert!(both.module("@demo/side").is_some());
    let mut tx = f.transaction(PackageOperation::Uninstall);
    let removed = tx
        .uninstall_package(&f.graph, "@demo/first", false)
        .unwrap();
    tx.commit().unwrap();
    assert!(removed.graph.diff(&f.load()).is_empty());
    assert!(removed.graph.module("@demo/first").is_none());
    assert!(removed.graph.module("@demo/second").is_some());
    assert!(removed.graph.module("@demo/side").is_some());
    assert_eq!(f.active().generation, 3);

    fs::remove_file(f.store.root().join("active-generation")).unwrap();
    let reason = load_authoring_snapshot(&f.graph).unwrap_err().to_string();
    assert!(reason.contains("no active pointer"), "{reason}");
    f.store.activate_generation(2).unwrap();
    let reason = load_authoring_snapshot(&f.graph).unwrap_err().to_string();
    assert!(
        reason.contains("does not match mesh.lock generation 3"),
        "{reason}"
    );
    f.store.activate_generation(3).unwrap();
    let mut lock = MeshLock::from_path(&f.lock).unwrap();
    lock.modules.get_mut("@demo/second").unwrap().version = "2.0.0".into();
    lock.save_exact(&f.lock).unwrap();
    let reason = load_authoring_snapshot(&f.graph).unwrap_err().to_string();
    assert!(
        reason.contains("activation object for @demo/second"),
        "{reason}"
    );
}

#[test]
fn explicit_authoring_entries_do_not_displace_active_objects() {
    let f = Fixture::new();
    let side = f.module("side");
    fs::rename(side, f.config.join("modules/manual")).unwrap();
    fs::write(&f.graph,json!({"mesh":{"modulesDir":"modules","modules":{"@demo/side":{"kind":"ui","path":"manual"}}}}).to_string()).unwrap();
    let source = f.module("managed");
    f.install(source.to_str().unwrap());
    for name in ["manual", "demo/managed"] {
        let path = f.config.join("modules").join(name).join("module.json");
        let content = fs::read_to_string(&path).unwrap();
        fs::write(path, content.replace("1.0.0", "2.0.0")).unwrap();
    }
    let graph = f.load();
    assert_eq!(
        graph.module("@demo/side").unwrap().manifest.version,
        "2.0.0"
    );
    assert_eq!(
        graph.module("@demo/managed").unwrap().manifest.version,
        "1.0.0"
    );
}

#[test]
fn git_evidence_binds_content_origin_and_commit_without_copying_urls() {
    let f = Fixture::new();
    let source = f.module("widget");
    let sha = repository(&source);
    let url = format!("{}#main", source.display());
    let mut tx = f.transaction(PackageOperation::Install);
    let staged = tx.stage_package_source(&url).unwrap();
    fs::write(
        staged[0].path().join("main.mesh"),
        "<template><text/></template>",
    )
    .unwrap();
    let reason = tx
        .install_staged(&f.graph, staged, None, true, InstallApproval::default())
        .err()
        .unwrap()
        .to_string();
    assert!(
        reason.contains("source revision for @demo/widget"),
        "{reason}"
    );
    tx.abort().unwrap();
    assert!(!f.lock.exists());
    assert!(f.store.active_snapshot().unwrap().is_none());

    f.install(&url);
    let snapshot = f.active();
    let mut untrusted = snapshot.clone();
    untrusted.generation += 1;
    assert!(f.store.publish_snapshot(&untrusted).is_err());
    assert_eq!(f.active(), snapshot);
    f.store.publish_snapshot(&snapshot).unwrap();
    let saved = MeshLock::from_path(&f.lock).unwrap();
    let id = "@demo/widget";
    assert_eq!(snapshot.verified_revision(id), Some(sha.as_str()));
    assert!(
        !serde_json::to_string(&snapshot)
            .unwrap()
            .contains(source.to_str().unwrap())
    );
    for index in 0..3 {
        let mut wrong = saved.clone();
        let entry = wrong.modules.get_mut(id).unwrap();
        match index {
            0 => entry.revision = Some("0".repeat(40)),
            1 => {
                entry.source = ModuleSource::Git {
                    url: "another".into(),
                    reference: None,
                }
            }
            _ => entry.revision = None,
        }
        let modules = f.config.join("modules");
        assert!(
            wrong
                .save_with_store(&f.lock, &modules, f.store.root())
                .is_err()
        );
        assert!(
            wrong
                .save_exact_with_store(&f.lock, &modules, f.store.root())
                .is_err()
        );
        assert_eq!(f.active(), snapshot);
        assert_eq!(MeshLock::from_path(&f.lock).unwrap(), saved);
    }
    let mut stale = saved.clone();
    stale.modules.get_mut(id).unwrap().revision = Some("1".repeat(40));
    stale.save_exact(&f.lock).unwrap();
    let reason = load_authoring_snapshot(&f.graph).unwrap_err().to_string();
    assert!(
        reason.contains("source revision for @demo/widget"),
        "{reason}"
    );
    saved.save_exact(&f.lock).unwrap();
    fs::remove_dir_all(&source).unwrap();
    f.install(f.module("local").to_str().unwrap());
    assert_eq!(f.active().verified_revision(id), Some(sha.as_str()));
    assert_eq!(f.active().verified_revision("@demo/local"), None);
    saved
        .save_exact_with_store(&f.lock, &f.config.join("modules"), f.store.root())
        .unwrap();
    assert_eq!(f.active(), snapshot);
}

#[test]
fn registry_steps_require_the_actual_checked_out_commit() {
    let f = Fixture::new();
    let source = f.module("registry");
    let sha = repository(&source);
    let mut step = RegistryStep {
        module_id: "@demo/registry".into(),
        version: "1.0.0".into(),
        source: ModuleSource::Registry {
            registry: f.root.join("index.json").display().to_string(),
            repository: source.display().to_string(),
            path: String::new(),
        },
        revision: "main".into(),
        digest: module_tree_digest(&source).unwrap(),
    };
    let mut tx = f.transaction(PackageOperation::Install);
    let reason = tx
        .stage_registry_modules(&[step.clone()])
        .unwrap_err()
        .to_string();
    assert!(reason.contains("registry source revision"), "{reason}");
    step.revision = sha.clone();
    let staged = tx.stage_registry_modules(&[step]).unwrap();
    tx.install_staged(&f.graph, staged, None, true, InstallApproval::default())
        .unwrap();
    tx.commit().unwrap();
    assert_eq!(
        f.active().verified_revision("@demo/registry"),
        Some(sha.as_str())
    );
}

#[test]
fn legacy_snapshot_reuse_remains_explicitly_unverified() {
    let f = Fixture::new();
    let source = f.module("previous");
    let sha = repository(&source);
    let stored = f.store.publish(&source).unwrap();
    let manifest = ModuleManifest::from_path(&source.join("module.json")).unwrap();
    let mut lock = MeshLock::new();
    lock.generation = 1;
    lock.upsert_module(
        &manifest,
        &source,
        &ModuleSource::Git {
            url: source.display().to_string(),
            reference: None,
        },
        Some(&sha),
        &[],
        false,
    )
    .unwrap();
    lock.save_exact(&f.lock).unwrap();
    let id = "@demo/previous";
    let mut legacy = ActivationSnapshot::new(
        1,
        std::collections::BTreeMap::from([(
            id.into(),
            ActivationModule {
                digest: stored.digest,
                version: "1.0.0".into(),
            },
        )]),
        None,
    )
    .unwrap();
    legacy.schema_version = 1;
    f.store.publish_snapshot(&legacy).unwrap();
    f.store.activate_generation(1).unwrap();
    assert!(f.load().module(id).is_some());
    f.install(f.module("local").to_str().unwrap());
    let upgraded = f.active();
    assert_eq!(upgraded.schema_version, 2);
    assert_eq!(upgraded.verified_revision(id), None);
    let mut current = MeshLock::from_path(&f.lock).unwrap();
    current.modules.get_mut(id).unwrap().revision = Some("0".repeat(40));
    assert!(
        current
            .save_with_store(&f.lock, &f.config.join("modules"), f.store.root())
            .is_err()
    );
    lock.save_exact_with_store(&f.lock, &f.config.join("modules"), f.store.root())
        .unwrap();
    assert_eq!(f.active(), legacy);
}

#[test]
fn refused_install_does_not_restore_over_concurrent_authoring_edits() {
    let f = Fixture::new();
    let source = f.module("existing");
    f.install(source.to_str().unwrap());
    let live = f.config.join("modules/demo/existing/main.mesh");
    let mut tx = f.transaction(PackageOperation::Install);
    let error = tx
        .install_package(
            &f.graph,
            source.to_str().unwrap(),
            None,
            true,
            InstallApproval::default(),
        )
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("already installed"), "{error}");
    fs::write(&live, "edited after refusal").unwrap();
    tx.abort().unwrap();
    assert_eq!(fs::read_to_string(&live).unwrap(), "edited after refusal");
    assert_eq!(f.active().generation, 1);
}

#[test]
fn removal_cannot_reactivate_a_shadowed_source() {
    let f = Fixture::new();
    let source = f.module("existing");
    f.install(source.to_str().unwrap());
    fs::rename(source, f.config.join("modules/alternate")).unwrap();
    assert!(
        f.load()
            .module("@demo/existing")
            .unwrap()
            .manifest_path
            .starts_with(f.store.root())
    );
    let mut tx = f.transaction(PackageOperation::Uninstall);
    let error = tx
        .uninstall_package(&f.graph, "@demo/existing", true)
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("reactivate another copy"), "{error}");
    tx.abort().unwrap();
    assert!(f.config.join("modules/demo/existing/main.mesh").is_file());
    assert!(f.config.join("modules/alternate/main.mesh").is_file());
    assert_eq!(f.active().generation, 1);
    assert_eq!(MeshLock::from_path(&f.lock).unwrap().generation, 1);
}

#[test]
fn first_install_rolls_back_created_directories_after_source_or_pointer_failure() {
    for point in ["replace.after_rename", "store.activate.after"] {
        let f = Fixture::new();
        fs::remove_dir(f.config.join("modules")).unwrap();
        let source = f.module("first");
        let before = fs::read(&f.graph).unwrap();
        let mut tx = f.transaction(PackageOperation::Install);
        {
            let _failure = crate::package::transaction::inject_failure_at(point);
            let reason = tx
                .install_package(
                    &f.graph,
                    source.to_str().unwrap(),
                    None,
                    true,
                    InstallApproval::default(),
                )
                .err()
                .unwrap()
                .to_string();
            assert!(reason.contains(point), "{reason}");
        }
        tx.abort().unwrap();
        assert_eq!(fs::read(&f.graph).unwrap(), before);
        assert!(!f.config.join("modules").exists());
        assert!(!f.lock.exists());
        assert!(f.store.active_snapshot().unwrap().is_none());
    }
}

#[test]
fn failed_commit_after_activation_keeps_edits_outside_the_install() {
    let f = Fixture::new();
    let retained = f.module("retained");
    let added = f.module("added");
    f.install(retained.to_str().unwrap());
    let saved = f.active();
    let mut tx = f.transaction(PackageOperation::Install);
    tx.install_package(
        &f.graph,
        added.to_str().unwrap(),
        None,
        true,
        InstallApproval::default(),
    )
    .unwrap();
    let journal: serde_json::Value =
        serde_json::from_slice(&fs::read(f.config.join(".mesh-package-transaction.json")).unwrap())
            .unwrap();
    let targets = journal["targets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["target"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(targets.contains(&"modules/demo/added"));
    assert!(!targets.contains(&"modules") && !targets.contains(&"profiles"));
    let editor = f.config.join("modules/demo/retained/main.mesh");
    fs::write(&editor, "edited after publication").unwrap();
    let side = f.config.join("profiles/other.json");
    fs::create_dir_all(side.parent().unwrap()).unwrap();
    fs::write(&side, "unrelated profile").unwrap();
    {
        let _failure = crate::package::transaction::inject_failure_at("commit.before");
        assert!(tx.commit().is_err());
    }
    assert_eq!(
        fs::read_to_string(editor).unwrap(),
        "edited after publication"
    );
    assert_eq!(fs::read_to_string(side).unwrap(), "unrelated profile");
    assert_eq!(f.active(), saved);
    assert!(!f.config.join("modules/demo/added").exists());
}

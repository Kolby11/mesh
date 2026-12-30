use super::{module, remove_snapshot_tree, temp_dir};
use crate::package::transaction::inject_failure_at;
use crate::package::*;
use std::collections::BTreeSet;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, SystemTime};

const CHILD_ROLE: &str = "MESH_PRIVATE_STORE_COLLECT_ROLE";
const CHILD_CONFIG: &str = "MESH_PRIVATE_STORE_COLLECT_CONFIG";
const CHILD_READY: &str = "store-collect-child-ready";

struct Fixture {
    root: PathBuf,
    config: PathBuf,
    store: ModuleStore,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let root = temp_dir(name);
        Self::at(root.join("config"), root)
    }

    fn at(config: PathBuf, root: PathBuf) -> Self {
        fs::create_dir_all(config.join("modules")).unwrap();
        let graph = config.join("module.json");
        if !graph.exists() {
            fs::write(
                graph,
                r#"{"mesh":{"schemaVersion":1,"modulesDir":"modules"}}"#,
            )
            .unwrap();
        }
        let store = ModuleStore::new(config.join(".mesh-store")).unwrap();
        Self {
            root,
            config,
            store,
        }
    }

    fn source(&self) -> PathBuf {
        self.config.join("modules/me/example")
    }

    fn lock_path(&self) -> PathBuf {
        self.config.join("mesh.lock")
    }

    fn edited_lock(&self, body: &str) -> MeshLock {
        module(&self.source(), body);
        let mut lock = MeshLock::load_or_default(&self.lock_path()).unwrap();
        lock.modules.insert(
            "@me/example".into(),
            LockedModule {
                version: "1.0.0".into(),
                source: ModuleSource::Path {
                    path: "modules/me/example".into(),
                },
                revision: None,
                digest: module_tree_digest(&self.source()).unwrap(),
                trust: Default::default(),
                signature: None,
                dependencies: Default::default(),
                requested_by: Default::default(),
            },
        );
        lock
    }

    /// One package commit: archive the lock, publish and activate the next
    /// generation.
    fn commit(&self, body: &str) -> u64 {
        let guard = crate::package::profile::acquire_control_plane_lock(&self.config).unwrap();
        let mut lock = self.edited_lock(body);
        MeshLock::archive(&self.lock_path(), &self.config.join("lock-history")).unwrap();
        let modules = self.config.join("modules");
        lock.save_with_store_locked(
            &self.lock_path(),
            self.store.root(),
            &guard,
            &Default::default(),
            |module_id| module_install_path(&modules, module_id),
        )
        .unwrap();
        lock.generation
    }

    fn commits(&self, count: usize) {
        for index in 0..count {
            self.commit(&format!("<template><text>{index}</text></template>"));
        }
    }

    fn collect(&self) -> StoreCollection {
        collect_package_garbage(&self.config, false).unwrap()
    }

    fn names(&self, relative: &str) -> BTreeSet<String> {
        match fs::read_dir(self.store.root().join(relative)) {
            Ok(entries) => entries
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect(),
            Err(_) => BTreeSet::new(),
        }
    }

    fn generations(&self) -> Vec<u64> {
        let mut generations = self
            .names("activations")
            .iter()
            .filter_map(|name| name.parse().ok())
            .collect::<Vec<u64>>();
        generations.sort_unstable();
        generations
    }

    /// Every surviving snapshot, the active one and every rollback target
    /// still resolve to verified objects.
    fn assert_consistent(&self) {
        for generation in self.generations() {
            self.store.activation_snapshot(generation).unwrap();
        }
        let lock = MeshLock::from_path(&self.lock_path()).unwrap();
        let active = self.store.active_snapshot().unwrap().unwrap();
        assert_eq!(active.generation, lock.generation);
        active.check_lock(&lock).unwrap();
        for (generation, path) in MeshLock::history(&self.config.join("lock-history")) {
            self.store
                .activation_snapshot(generation)
                .unwrap()
                .check_lock(&MeshLock::from_path(&path).unwrap())
                .unwrap();
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            remove_snapshot_tree(&self.root);
        }
    }
}

fn child_role() -> Option<(String, Fixture)> {
    let role = std::env::var(CHILD_ROLE).ok()?;
    let config = PathBuf::from(std::env::var_os(CHILD_CONFIG).unwrap());
    let fixture = Fixture::at(config.clone(), config);
    Some((role, fixture))
}

/// Tells the parent the child holds its state, then waits to be killed.
fn child_holds(fixture: Fixture) -> ! {
    std::mem::forget(fixture);
    println!("{CHILD_READY}");
    loop {
        std::thread::park();
    }
}

fn spawn_child(test: &str, role: &str, config: &Path) -> Child {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            &format!("package::content_store::tests::collect::{test}"),
            "--nocapture",
        ])
        .env(CHILD_ROLE, role)
        .env(CHILD_CONFIG, config)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let ready = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .any(|line| line.is_ok_and(|line| line.contains(CHILD_READY)));
    if !ready {
        let _ = child.kill();
        let _ = child.wait();
        panic!("{role} child exited before it was ready");
    }
    child
}

fn kill(mut child: Child) {
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn collection_keeps_the_active_and_archived_generations_and_shared_objects() {
    let f = Fixture::new("collect-window");
    f.commits(13);
    // Generation 14 names the object generation 1 published.
    assert_eq!(f.commit("<template><text>0</text></template>"), 14);
    assert_eq!(f.names("objects/sha256").len(), 13);

    let preview = collect_package_garbage(&f.config, true).unwrap();
    assert_eq!(preview.removed_generations, [1, 2, 3]);
    assert_eq!(preview.removed_objects.len(), 2);
    assert_eq!(f.generations().len(), 14);
    assert_eq!(f.names("objects/sha256").len(), 13);

    let report = f.collect();
    assert_eq!(
        report,
        StoreCollection {
            dry_run: false,
            ..preview.clone()
        }
    );
    assert_eq!(report.retained_generations, (4..=14).collect::<Vec<_>>());
    assert_eq!(report.retained_objects, 11);
    assert!(report.reclaimed_bytes > 0);
    assert_eq!(f.generations(), (4..=14).collect::<Vec<_>>());
    assert_eq!(f.names("objects/sha256").len(), 11);
    assert!(f.names("trash").is_empty());
    f.assert_consistent();

    let again = f.collect();
    assert!(again.removed_generations.is_empty() && again.removed_objects.is_empty());
    assert_eq!(again.reclaimed_bytes, 0);
}

#[test]
fn rollback_keeps_newer_archived_generations_and_reserves_published_numbers() {
    let f = Fixture::new("collect-rollback");
    f.commits(14);
    f.collect();

    let history = f.config.join("lock-history");
    let target = MeshLock::from_path(&history.join("mesh-6.lock")).unwrap();
    module(&f.source(), "<template><text>5</text></template>");
    MeshLock::archive(&f.lock_path(), &history).unwrap();
    target
        .save_exact_with_store(&f.lock_path(), &f.config.join("modules"), f.store.root())
        .unwrap();

    // Archiving generation 14 pushed generation 4 out of the rollback window.
    let report = f.collect();
    assert_eq!(report.removed_generations, [4]);
    assert_eq!(f.store.active_snapshot().unwrap().unwrap().generation, 6);
    f.assert_consistent();

    let active = f.store.active_snapshot().unwrap().unwrap();
    let pending = ActivationSnapshot::new(15, active.modules.clone(), None).unwrap();
    f.store.publish_snapshot(&pending).unwrap();
    assert!(f.collect().retained_generations.contains(&15));

    assert_eq!(f.commit("<template><text>after</text></template>"), 16);
    assert_eq!(f.collect().removed_generations, [15]);
    assert_eq!(f.commit("<template><text>later</text></template>"), 17);
    f.assert_consistent();
}

#[test]
fn an_interrupted_collection_leaves_every_kept_generation_readable() {
    for (point, generations, objects, leftovers) in [
        ("store.collect.after_generations", 0, 3, 3),
        ("store.collect.after_objects", 0, 0, 6),
    ] {
        let f = Fixture::new("collect-interrupted");
        f.commits(14);
        {
            let _failure = inject_failure_at(point);
            collect_package_garbage(&f.config, false).unwrap_err();
        }
        assert_eq!(f.generations(), (4..=14).collect::<Vec<_>>());
        f.assert_consistent();
        // A package commit over the interrupted store still works.
        assert_eq!(f.commit("<template><text>resumed</text></template>"), 15);

        let report = f.collect();
        assert_eq!(report.removed_generations.len(), generations + 1, "{point}");
        assert_eq!(report.removed_objects.len(), objects + 1, "{point}");
        assert_eq!(report.removed_leftovers, leftovers, "{point}");
        assert!(f.names("trash").is_empty());
        assert_eq!(f.names("objects/sha256").len(), 11);
        f.assert_consistent();
    }
}

#[test]
fn collection_refuses_a_store_it_cannot_fully_read() {
    let f = Fixture::new("collect-fail-closed");
    f.commits(14);
    let history = f.config.join("lock-history");
    let archived = fs::read(history.join("mesh-7.lock")).unwrap();

    fs::write(history.join("mesh-7.lock"), "{").unwrap();
    collect_package_garbage(&f.config, false).unwrap_err();
    fs::write(history.join("mesh-7.lock"), archived).unwrap();

    let stray = f.store.root().join("objects/sha256").join("0".repeat(64));
    fs::write(&stray, "not a tree").unwrap();
    collect_package_garbage(&f.config, false).unwrap_err();
    fs::remove_file(stray).unwrap();

    let pin = f.store.root().join("pins");
    fs::create_dir_all(&pin).unwrap();
    std::os::unix::fs::symlink(history.join("mesh-7.lock"), pin.join("linked")).unwrap();
    collect_package_garbage(&f.config, false).unwrap_err();
    fs::remove_file(pin.join("linked")).unwrap();

    assert_eq!(f.generations().len(), 14);
    assert_eq!(f.names("objects/sha256").len(), 14);

    // Names the store did not create are never removed.
    fs::write(f.store.root().join("objects/sha256/README"), "kept").unwrap();
    fs::write(f.store.root().join("activations/notes"), "kept").unwrap();
    assert_eq!(f.collect().removed_generations, [1, 2, 3]);
    assert!(f.store.root().join("objects/sha256/README").is_file());
    assert!(f.store.root().join("activations/notes").is_file());
    f.assert_consistent();
}

#[test]
fn only_old_staging_directories_are_removed() {
    let f = Fixture::new("collect-staging");
    f.commits(1);
    let staging = f.store.root().join("staging");
    for name in ["object-1-1-0", "object-1-2-0"] {
        fs::create_dir_all(staging.join(name).join("src")).unwrap();
        fs::write(staging.join(name).join("src/main.mesh"), "partial").unwrap();
    }
    fs::File::open(staging.join("object-1-1-0"))
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(2 * 60 * 60))
        .unwrap();

    let report = f.collect();
    assert_eq!(report.removed_leftovers, 1);
    assert_eq!(report.reclaimed_bytes, 7);
    assert_eq!(
        f.names("staging"),
        BTreeSet::from(["object-1-2-0".to_string()])
    );
}

#[test]
fn collection_races_package_commits_without_losing_a_referenced_object() {
    let f = Fixture::new("collect-race");
    f.commits(1);
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        let collector = scope.spawn(|| {
            let mut removed = 0;
            while !done.load(std::sync::atomic::Ordering::Acquire) {
                removed += f.collect().removed_generations.len();
                // `flock` is not fair: leave the committing thread a turn.
                std::thread::sleep(Duration::from_millis(2));
            }
            removed
        });
        f.commits(30);
        done.store(true, std::sync::atomic::Ordering::Release);
        let removed = collector.join().unwrap() + f.collect().removed_generations.len();
        assert_eq!(removed, 20);
    });
    assert_eq!(f.generations(), (21..=31).collect::<Vec<_>>());
    assert_eq!(f.names("objects/sha256").len(), 11);
    f.assert_consistent();
}

#[test]
fn a_generation_this_process_loaded_is_kept_while_it_runs() {
    let f = Fixture::new("collect-own-pin");
    f.commits(1);
    let abandoned = f.store.root().join("pins/999-1-0");
    fs::create_dir_all(abandoned.parent().unwrap()).unwrap();
    fs::write(&abandoned, "1\n").unwrap();
    let graph = load_installed_module_graph(&f.config.join("module.json")).unwrap();
    let loaded = graph.module("@me/example").unwrap().manifest_path.clone();
    assert!(loaded.starts_with(f.store.root()));
    // Pinning swept the pin no process holds.
    assert_eq!(f.names("pins").len(), 1);
    assert!(!abandoned.exists());
    f.commits(12);

    let report = f.collect();
    assert_eq!(report.removed_generations, [2]);
    assert!(loaded.is_file());
    f.store.activation_snapshot(1).unwrap();
}

#[test]
fn a_generation_another_process_loaded_is_kept_until_that_process_dies() {
    if let Some((role, f)) = child_role() {
        assert_eq!(role, "reader");
        load_installed_module_graph(&f.config.join("module.json")).unwrap();
        child_holds(f);
    }
    let f = Fixture::new("collect-reader");
    f.commits(1);
    let reader = spawn_child(
        "a_generation_another_process_loaded_is_kept_until_that_process_dies",
        "reader",
        &f.config,
    );
    f.commits(12);

    let report = f.collect();
    assert_eq!(report.removed_generations, [2]);
    assert_eq!(f.names("pins").len(), 1);
    f.store.activation_snapshot(1).unwrap();

    kill(reader);
    assert_eq!(
        collect_package_garbage(&f.config, true)
            .unwrap()
            .removed_generations,
        [1]
    );
    assert_eq!(f.names("pins").len(), 1);
    assert_eq!(f.collect().removed_generations, [1]);
    assert!(f.names("pins").is_empty());
    f.assert_consistent();
}

#[test]
fn collection_waits_for_another_process_and_recovers_the_transaction_it_died_in() {
    if let Some((role, f)) = child_role() {
        assert_eq!(role, "writer");
        let mut transaction =
            PackageTransaction::begin(&f.config, PackageOwner::Cli, PackageOperation::Update)
                .unwrap();
        transaction.protect(&f.source()).unwrap();
        let mut lock = f.edited_lock("<template><text>interrupted</text></template>");
        let root = RootModuleGraphManifest::from_path(&f.config.join("module.json")).unwrap();
        transaction
            .save_lock(&mut lock, &root, &f.config.join("modules"))
            .unwrap();
        assert_eq!(lock.generation, 4);
        std::mem::forget(transaction);
        child_holds(f);
    }
    let f = Fixture::new("collect-writer");
    f.commits(3);
    let before = fs::read(f.source().join("src/main.mesh")).unwrap();
    let writer = spawn_child(
        "collection_waits_for_another_process_and_recovers_the_transaction_it_died_in",
        "writer",
        &f.config,
    );
    assert_eq!(f.store.active_snapshot().unwrap().unwrap().generation, 4);

    let (sender, receiver) = std::sync::mpsc::channel();
    let config = f.config.clone();
    let collector = std::thread::spawn(move || {
        sender
            .send(collect_package_garbage(&config, false))
            .unwrap();
    });
    assert!(
        receiver.recv_timeout(Duration::from_millis(400)).is_err(),
        "collection ran beside an open package transaction"
    );
    assert_eq!(f.generations(), [1, 2, 3, 4]);

    kill(writer);
    let report = receiver
        .recv_timeout(Duration::from_secs(60))
        .unwrap()
        .unwrap();
    collector.join().unwrap();

    // The journal restored generation 3; generation 4 only keeps its number.
    assert!(report.removed_generations.is_empty());
    assert_eq!(report.retained_generations, [1, 2, 3, 4]);
    assert_eq!(f.store.active_snapshot().unwrap().unwrap().generation, 3);
    assert_eq!(fs::read(f.source().join("src/main.mesh")).unwrap(), before);
    assert!(!f.config.join(".mesh-package-transaction.json").exists());
    f.assert_consistent();
    assert_eq!(f.commit("<template><text>next</text></template>"), 5);
    assert_eq!(f.collect().removed_generations, [4]);
    f.assert_consistent();
}

#[test]
fn collection_recovers_an_abandoned_transaction_before_choosing_roots() {
    let f = Fixture::new("collect-journal");
    f.commits(12);
    let mut transaction =
        PackageTransaction::begin(&f.config, PackageOwner::Cli, PackageOperation::Update).unwrap();
    transaction.protect(&f.source()).unwrap();
    let mut lock = f.edited_lock("<template><text>abandoned</text></template>");
    let root = RootModuleGraphManifest::from_path(&f.config.join("module.json")).unwrap();
    transaction
        .save_lock(&mut lock, &root, &f.config.join("modules"))
        .unwrap();
    // Without the journal, archiving generation 12 would drop generation 2.
    assert!(!f.config.join("lock-history/mesh-2.lock").exists());
    transaction.abandon();

    let report = f.collect();
    assert_eq!(report.removed_generations, [1]);
    assert!(f.config.join("lock-history/mesh-2.lock").exists());
    assert_eq!(f.store.active_snapshot().unwrap().unwrap().generation, 12);
    f.assert_consistent();
}

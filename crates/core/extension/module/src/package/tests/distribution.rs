use super::super::*;
use super::common::temp_dir;
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};

struct Fixture {
    dir: PathBuf,
    graph: PathBuf,
    local: PathBuf,
    external: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = temp_dir("distribution");
        let fixture = Self {
            graph: dir.join("config/module.json"),
            local: dir.join("config/modules"),
            external: dir.join("distribution"),
            dir,
        };
        fs::create_dir_all(&fixture.local).unwrap();
        fs::create_dir_all(&fixture.external).unwrap();
        fixture.configure(json!({}));
        fixture
    }

    fn configure(&self, mut mesh: Value) {
        mesh["modulesDir"] = json!("modules");
        if mesh.get("readOnlyRoots").is_none() {
            mesh["readOnlyRoots"] = json!([self.external]);
        }
        fs::write(
            &self.graph,
            json!({"name":"@me/config","mesh":mesh}).to_string(),
        )
        .unwrap();
    }

    fn load(&self) -> InstalledModuleGraph {
        load_authoring_snapshot(&self.graph).unwrap()
    }

    fn error(&self, contains: &str) {
        let reason = load_authoring_snapshot(&self.graph)
            .unwrap_err()
            .to_string();
        assert!(reason.contains(contains), "{reason}");
    }

    fn module(&self, relative: &str, id: &str) -> PathBuf {
        let dir = self.dir.join(relative);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("module.json"),json!({"name":id,"version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"ui","entry":"main.mesh","surface":{"anchor":"top"}}}).to_string()).unwrap();
        fs::write(dir.join("main.mesh"), "<template><box/></template>").unwrap();
        dir
    }

    fn bundle(&self) -> PathBuf {
        let dir = self.external.join("family");
        self.module("distribution/family/panel", "@demo/work-panel");
        self.module("distribution/family/samples/not-public", "@demo/example");
        fs::create_dir_all(dir.join("shell")).unwrap();
        fs::write(dir.join("shell/module.json"),json!({"name":"@demo/work-desk","version":"1.0.0","mesh":{
            "apiVersion":"0.1","kind":"composition","compose":{"roots":{"@demo/work-panel#default":{"module":"@demo/work-panel"}}}
        }}).to_string()).unwrap();
        fs::write(
            dir.join("bundle.json"),
            json!({
                "schemaVersion":1,"name":"@demo/work","version":"1.0.0","shell":"@demo/work-desk",
                "modules":["shell","panel"],"requires":{"@demo/base":"^1"}
            })
            .to_string(),
        )
        .unwrap();
        dir
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn no_distribution_search_without_an_explicit_absolute_root() {
    let f = Fixture::new();
    f.module("distribution/panel", "@demo/panel");
    fs::write(&f.graph, r#"{"mesh":{"modulesDir":"modules"}}"#).unwrap();
    assert!(f.load().module("@demo/panel").is_none());
    let root = RootModuleGraphManifest::from_path(&f.graph).unwrap();
    assert!(root.read_only_roots.is_empty());
    assert!(
        serde_json::to_value(&root)
            .unwrap()
            .get("readOnlyRoots")
            .is_none()
    );
    for roots in [
        json!([""]),
        json!(["/"]),
        json!(["relative"]),
        json!(["/path/../escape"]),
        json!([f.external, f.external.join("panel")]),
        json!([f.local]),
        json!([f.dir]),
        json!([f.local.join("candidate")]),
        json!([f.dir.join("config/.mesh-store")]),
        json!([f.dir.join("missing")]),
    ] {
        f.configure(json!({"readOnlyRoots":roots}));
        f.error("readOnlyRoots");
    }
}

#[test]
fn graph_loads_only_declared_members_and_keeps_origins_out_of_writable_state() {
    let f = Fixture::new();
    let bundle = f.bundle();
    let base = f.module("distribution/lib/base", "@demo/base");
    f.module("config/modules/personal", "@demo/local");
    let before = module_tree_digest(&f.external).unwrap();
    let graph = f.load();
    assert_eq!(graph.modules().len(), 4);
    assert!(graph.module("@demo/example").is_none());
    let panel = graph.module("@demo/work-panel").unwrap();
    assert_eq!(panel.manifest_path, bundle.join("panel/module.json"));
    assert_eq!(Path::new(&panel.path), bundle.join("panel"));
    assert_eq!(panel.trust, TrustTier::Local);
    assert_eq!(
        graph
            .read_only_source("@demo/work-panel")
            .unwrap()
            .bundle
            .as_deref(),
        Some("@demo/work")
    );
    assert_eq!(
        graph.read_only_source("@demo/work").unwrap().root,
        f.external
    );
    assert!(graph.read_only_source("@demo/local").is_none());
    assert!(
        graph
            .read_only_source("@demo/base")
            .unwrap()
            .bundle
            .is_none()
    );
    assert_eq!(
        graph.module("@demo/base").unwrap().manifest_path,
        base.join("module.json")
    );
    assert_eq!(graph.read_only_bundles()["@demo/work"].members.len(), 2);
    let profile =
        ShellProfile::from_json_str(r#"{"schemaVersion":3,"from":{"module":"@demo/work-desk"}}"#)
            .unwrap();
    let selected = load_authoring_snapshot_for_profile(&f.graph, &profile).unwrap();
    assert!(selected.module("@demo/work-panel").unwrap().enabled);
    assert!(!selected.module("@demo/local").unwrap().enabled);
    let mut root = RootModuleGraphManifest::from_path(&f.graph).unwrap();
    assert!(root.modules.is_empty() && root.capability_approvals.is_empty());
    root.disabled.push("@demo/work-panel".into());
    root.save(&f.graph).unwrap();
    assert!(!f.load().module("@demo/work-panel").unwrap().enabled);
    let root = RootModuleGraphManifest::from_path(&f.graph).unwrap();
    assert_eq!(root.read_only_roots, [f.external.clone()]);
    assert!(root.modules.is_empty());
    assert!(!f.graph.with_file_name("mesh.lock").exists());
    assert_eq!(module_tree_digest(&f.external).unwrap(), before);
}

#[test]
fn direct_module_and_bundle_roots_work_with_an_explicit_writable_inventory() {
    let f = Fixture::new();
    f.module("config/modules/personal", "@demo/local");
    f.module("config/modules/unused", "@demo/unused");
    let bundle = f.bundle();
    let base = f.module("distribution/base", "@demo/base");
    f.configure(json!({"readOnlyRoots":[base,bundle],"modules":{"@demo/local":{"kind":"ui","path":"personal"}}}));
    let graph = f.load();
    assert!(graph.module("@demo/unused").is_none());
    assert_eq!(
        graph.module("@demo/base").unwrap().manifest_path,
        base.join("module.json")
    );
    assert_eq!(
        graph.read_only_source("@demo/work-panel").unwrap().root,
        bundle
    );
}

#[test]
fn disabled_and_managed_names_cannot_be_shadowed_even_by_a_bundle_alias() {
    let f = Fixture::new();
    f.module("distribution/a", "@demo/base");
    f.module("config/modules/b", "@demo/base");
    f.configure(json!({"disabled":["@demo/base"]}));
    f.error("duplicate_module: @demo/base");
    fs::remove_dir_all(f.local.join("b")).unwrap();
    f.bundle();
    f.module("config/modules/conflict", "@demo/work");
    f.error("duplicate_module: @demo/work");
    fs::remove_dir_all(f.local.join("conflict")).unwrap();
    f.module("another/root", "@demo/work-panel");
    f.configure(json!({"readOnlyRoots":[f.external,f.dir.join("another")]}));
    f.error("duplicate_module: @demo/work-panel");
}

#[test]
fn a_locked_id_stays_reserved_when_the_managed_tree_is_missing() {
    let f = Fixture::new();
    let module = f.module("distribution/a", "@demo/panel");
    let parsed = ModuleManifest::from_path(&module.join("module.json")).unwrap();
    let mut lock = MeshLock::new();
    lock.upsert_module(
        &parsed,
        &module,
        &ModuleSource::Path {
            path: "/previous/source".into(),
        },
        None,
        &[],
        false,
    )
    .unwrap();
    lock.save(&f.graph.with_file_name("mesh.lock")).unwrap();
    f.error("duplicate_module: @demo/panel");
}

#[test]
fn bundle_dependencies_and_member_paths_are_validated_as_a_unit() {
    let f = Fixture::new();
    let bundle = f.bundle();
    f.error("needs @demo/base");
    f.module("config/modules/base", "@demo/base");
    assert!(f.load().module("@demo/work-panel").is_some());
    let path = bundle.join("bundle.json");
    let mut spec: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    spec["modules"] = json!(["../outside"]);
    fs::write(path, spec.to_string()).unwrap();
    f.error("bundle member");
}

#[test]
fn external_modules_cannot_claim_core_or_bypass_provenance_policy() {
    let f = Fixture::new();
    let source = f.module("distribution/pretender", "@mesh/pretender");
    f.error("reserved");
    fs::remove_dir_all(source).unwrap();
    f.module("distribution/app", "@demo/base");
    f.bundle();
    f.configure(json!({"trustPolicy":{"minimum":"verified"}}));
    let graph = f.load();
    assert!(graph.modules().iter().all(|node| !node.enabled));
    assert!(
        graph
            .diagnostics()
            .iter()
            .any(|d| d.module_id == "@demo/base" && d.status == "trust_policy_blocked")
    );
    assert!(
        graph
            .diagnostics()
            .iter()
            .any(|d| d.module_id == "@demo/work-panel" && d.message.contains("read-only bundle"))
    );
}

#[cfg(unix)]
#[test]
fn distribution_discovery_rejects_symlinked_roots_markers_and_member_files() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let other = f.module("other", "@demo/other");
    symlink(&other, f.external.join("link")).unwrap();
    f.error("symlink");
    f.configure(json!({"readOnlyRoots":[f.external.join("link")]}));
    f.error("symlink");
    fs::remove_file(f.external.join("link")).unwrap();
    f.configure(json!({}));
    symlink(other.join("module.json"), f.external.join("bundle.json")).unwrap();
    f.error("regular file");
    fs::remove_file(f.external.join("bundle.json")).unwrap();
    let bundle = f.bundle();
    symlink(other.join("main.mesh"), bundle.join("panel/linked.mesh")).unwrap();
    f.error("symlink");
}

#[test]
fn external_source_changes_invalidate_the_graph_even_at_the_same_version() {
    let f = Fixture::new();
    let source = f.module("distribution/panel", "@demo/panel");
    let graph = f.load();
    fs::write(
        source.join("main.mesh"),
        "<template><text value=\"Changed\"/></template>",
    )
    .unwrap();
    let changed = f.load();
    assert_ne!(graph.revision(), changed.revision());
    assert_eq!(graph.diff(&changed).updated_modules, ["@demo/panel"]);
}

#[test]
fn broken_local_manifests_reserve_their_declared_ids() {
    let f = Fixture::new();
    let local = f.module("config/modules/local", "@demo/panel");
    fs::write(
        local.join("module.json"),
        json!({"name":"@demo/panel","mesh":{"kind":"unknown"}}).to_string(),
    )
    .unwrap();
    f.module("distribution/panel", "@demo/panel");
    f.error("duplicate_module: @demo/panel");
}

#[test]
fn future_runtime_module_reserves_its_id_and_holds_only_the_same_origin() {
    let f = Fixture::new();
    let source = f.module("distribution/panel", "@demo/panel");
    let before = f.load();
    fs::write(
        source.join("module.json"),
        json!({"name":"@demo/panel","version":"2.0.0","mesh":{
            "apiVersion":"0.1","kind":"new","minRuntime":RUNTIME_REVISION + 1
        }})
        .to_string(),
    )
    .unwrap();
    let cold = f.load();
    assert!(cold.module("@demo/panel").is_none());
    assert_eq!(
        cold.runtime_incompatibilities()[0].hold,
        RuntimeHold::Excluded
    );
    assert_eq!(
        cold.read_only_source("@demo/panel").unwrap().root,
        f.external
    );
    let held = load_installed_module_graph_retaining(&f.graph, None, &before).unwrap();
    assert_eq!(
        held.module("@demo/panel").unwrap().manifest.version,
        "1.0.0"
    );
    assert_eq!(held.runtime_incompatibilities()[0].hold, RuntimeHold::Held);
    fs::rename(source, f.external.join("repackaged")).unwrap();
    let moved = load_installed_module_graph_retaining(&f.graph, None, &before).unwrap();
    assert!(moved.module("@demo/panel").is_none());
    f.module("config/modules/local", "@demo/panel");
    f.error("duplicate_module: @demo/panel");
    fs::write(
        f.external.join("repackaged/module.json"),
        json!({"name":"@demo/../bad","mesh":{"minRuntime":RUNTIME_REVISION+1}}).to_string(),
    )
    .unwrap();
    f.error("contained @scope/name");
}

#[test]
fn changing_only_the_bundle_release_invalidates_each_declared_member() {
    let f = Fixture::new();
    let path = f.bundle().join("bundle.json");
    f.module("distribution/base", "@demo/base");
    let before = f.load();
    let mut spec: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    spec["version"] = json!("2.0.0");
    fs::write(path, spec.to_string()).unwrap();
    let after = f.load();
    assert_ne!(before.revision(), after.revision());
    assert_eq!(
        before.diff(&after).updated_modules,
        ["@demo/work-desk", "@demo/work-panel"]
    );
}

#[test]
fn external_module_cannot_be_designated_as_an_editable_fork() {
    let f = Fixture::new();
    f.module("distribution/panel", "@demo/panel");
    f.module("config/modules/local", "@demo/local");
    let profile = ShellProfile::from_json_str(
        r#"{"schemaVersion":3,"dependencyForks":{"@demo/local":"@demo/panel"}}"#,
    )
    .unwrap();
    let reason = load_authoring_snapshot_for_profile(&f.graph, &profile)
        .unwrap_err()
        .to_string();
    assert!(reason.contains("cannot be the editable fork"), "{reason}");
}

#[cfg(unix)]
#[test]
fn writable_tree_cannot_cross_a_symlink_around_a_parent_component() {
    let f = Fixture::new();
    fs::create_dir_all(f.external.join("child")).unwrap();
    std::os::unix::fs::symlink(f.external.join("child"), f.dir.join("config/link")).unwrap();
    for path in ["link/../modules", "missing/../link"] {
        fs::write(
            &f.graph,
            json!({"mesh":{"modulesDir":path,"readOnlyRoots":[f.external]}}).to_string(),
        )
        .unwrap();
        f.error("symlink");
    }
}

#[cfg(unix)]
#[test]
fn signed_store_modules_make_writable_local_forks_without_reusing_signatures() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let source = f.module("distribution/panel", "@demo/panel");
    fs::create_dir_all(source.join("assets")).unwrap();
    fs::write(source.join("assets/module.sig"), "ordinary data").unwrap();
    fs::write(source.join("helper"), "fixture").unwrap();
    fs::set_permissions(source.join("helper"), fs::Permissions::from_mode(0o555)).unwrap();

    let key = f.dir.join("publisher.der");
    let private =
        ring::signature::Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
    fs::write(&key, private.as_ref()).unwrap();
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
    let public = sign_module(&source, "publisher", &key).unwrap();
    let mut root = RootModuleGraphManifest::from_path(&f.graph).unwrap();
    root.trust_policy.keys.insert(
        "publisher".into(),
        TrustedKey {
            algorithm: "ed25519".into(),
            public_key: public,
        },
    );
    root.disabled.push("@demo/panel".into());
    root.save(&f.graph).unwrap();
    for file in ["module.json", "main.mesh", "module.sig"] {
        fs::set_permissions(source.join(file), fs::Permissions::from_mode(0o444)).unwrap();
    }
    let before = module_tree_digest(&source).unwrap();
    let graph = f.load();
    assert_eq!(
        graph.module("@demo/panel").unwrap().trust,
        TrustTier::Verified
    );
    graph.check_fork_source("@demo/panel").unwrap();

    let fork = f.local.join("fork");
    create_fork(&source, "@demo/panel", "1.0.0", "@me/panel", &fork).unwrap();
    assert_eq!(module_tree_digest(&source).unwrap(), before);
    assert!(source.join("module.sig").is_file());
    assert!(!fork.join("module.sig").exists());
    assert!(fork.join("assets/module.sig").is_file());
    assert!(diff_fork(&fork, &source).unwrap().upstream.is_empty());
    assert_eq!(
        fs::metadata(source.join("module.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o444
    );
    assert_eq!(
        fs::metadata(fork.join("helper"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o755
    );
    fs::write(fork.join("main.mesh"), "<template><box/></template>").unwrap();
    let graph = f.load();
    assert_eq!(graph.module("@me/panel").unwrap().trust, TrustTier::Local);
    assert!(graph.module("@me/panel").unwrap().enabled);

    root.trust_policy.minimum = TrustTier::Verified;
    root.save(&f.graph).unwrap();
    let reason = f
        .load()
        .check_fork_source("@demo/panel")
        .unwrap_err()
        .to_string();
    assert!(reason.contains("local provenance"), "{reason}");
    root.trust_policy.minimum = TrustTier::Local;
    root.trust_policy.keys.clear();
    root.save(&f.graph).unwrap();
    let reason = f
        .load()
        .check_fork_source("@demo/panel")
        .unwrap_err()
        .to_string();
    assert!(reason.contains("provenance was rejected"), "{reason}");
}

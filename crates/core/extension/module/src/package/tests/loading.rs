use super::super::*;
use super::common::*;
use std::fs;

#[test]
fn load_installed_module_graph_auto_discovers_modules() {
    let root = temp_dir("auto-discovery-test");
    let config_dir = root.join("config");
    let modules_dir = root.join("modules");
    fs::create_dir_all(&config_dir).unwrap();
    fs::create_dir_all(modules_dir.join("frontend/panel")).unwrap();
    fs::create_dir_all(modules_dir.join("backend/audio")).unwrap();

    fs::write(
        modules_dir.join("frontend/panel/module.json"),
        r#"{ "name": "@me/panel", "version": "0.1.0", "mesh": { "apiVersion": "0.1", "kind": "ui", "entry": "src/main.mesh", "surface": { "anchor": "top" }, "accessibility": { "role": "toolbar" } } }"#,
    )
    .unwrap();
    fs::write(
        modules_dir.join("backend/audio/module.json"),
        r#"{ "name": "@me/audio-backend", "version": "0.1.0", "mesh": { "apiVersion": "0.1", "kind": "backend", "entry": "src/main.luau", "implements": [{ "interface": "me.audio", "version": "1.0", "provider": "demo" }] } }"#,
    )
    .unwrap();

    // Decisions-only root graph: no `modules` inventory, one disabled module.
    fs::write(
        config_dir.join("module.json"),
        r#"{ "name": "@me/config", "version": "0.1.0", "mesh": { "schemaVersion": 1, "modulesDir": "../modules", "disabled": ["@me/audio-backend"] } }"#,
    )
    .unwrap();

    let graph = load_installed_module_graph(&config_dir.join("module.json")).unwrap();

    // Both modules are discovered from disk without a `modules` map...
    assert!(graph.module("@me/panel").unwrap().enabled);
    // ...and the `disabled` decision is honored.
    assert!(!graph.module("@me/audio-backend").unwrap().enabled);
    let frontends = graph.frontend_modules();
    assert_eq!(frontends.len(), 1);
    assert_eq!(frontends[0].id, "@me/panel");
}

#[test]
fn module_loader_resolves_keyed_external_interface_contract() {
    let root = temp_dir("external-interface-contract");
    fs::write(
        root.join("module.json"),
        r#"{
  "name": "@me/audio-interface",
  "version": "0.1.0",
  "mesh": {
    "apiVersion": "0.1",
    "kind": "interface",
    "interface": {
      "name": "me.audio",
      "version": "1.0",
      "contract": "contract.json"
    }
  }
}"#,
    )
    .unwrap();
    fs::write(
        root.join("contract.json"),
        r#"{
            "state": { "percent": "float" },
            "methods": {
                "set_percent": {
                    "signature": "(value: float)",
                    "stateBinding": { "field": "percent", "fromArg": "value" }
                }
            },
            "events": { "Changed": {} }
        }"#,
    )
    .unwrap();

    let loaded = load_module_manifest(&root).unwrap();
    let declaration = loaded.manifest.mesh.interface.as_ref().unwrap();
    let contract = declaration.contract.as_ref().unwrap();
    let parsed = mesh_core_service::parse_interface_contract(
        &declaration.name,
        declaration.version.as_deref().unwrap(),
        contract,
    )
    .unwrap();
    assert_eq!(parsed.methods[0].name, "set_percent");
    assert_eq!(parsed.events[0].name, "Changed");

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn module_loader_bounds_external_interface_contract_reads() {
    let root = temp_dir("oversized-interface-contract");
    fs::write(
        root.join("module.json"),
        r#"{ "name": "@me/audio-interface", "version": "0.1.0", "mesh": { "apiVersion": "0.1",
            "kind": "interface", "interface": { "name": "me.audio", "version": "1.0", "contract": "contract.json" } } }"#,
    )
    .unwrap();
    let padding = " ".repeat(1024 * 1024);
    fs::write(root.join("contract.json"), format!("{{{padding}}}")).unwrap();

    let error = load_module_manifest(&root).unwrap_err().to_string();
    assert!(error.contains("exceeds"), "{error}");

    fs::remove_file(root.join("contract.json")).unwrap();
    fs::write(root.join("real.json"), "{}").unwrap();
    std::os::unix::fs::symlink(root.join("real.json"), root.join("contract.json")).unwrap();
    assert!(load_module_manifest(&root).is_err());

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn load_installed_module_graph_loads_explicit_inventory() {
    let root = temp_dir("explicit-installed-graph");
    let config_dir = root.join("config");
    let modules_dir = root.join("modules");
    fs::create_dir_all(&config_dir).unwrap();

    for (path, id) in [("panel", "@me/panel"), ("settings", "@me/settings")] {
        let module_dir = modules_dir.join(path);
        fs::create_dir_all(&module_dir).unwrap();
        fs::write(
            module_dir.join("module.json"),
            format!(
                r#"{{ "name": "{id}", "version": "0.1.0", "mesh": {{ "apiVersion": "0.1", "kind": "ui", "entry": "src/main.mesh" }} }}"#
            ),
        )
        .unwrap();
    }

    fs::write(
        config_dir.join("module.json"),
        r#"{
  "name": "@me/config",
  "version": "0.1.0",
  "mesh": {
    "schemaVersion": 1,
    "modulesDir": "../modules",
    "modules": {
      "@me/panel": { "kind": "ui", "path": "panel", "enabled": true },
      "@me/settings": { "kind": "ui", "path": "settings", "enabled": false }
    }
  }
}"#,
    )
    .unwrap();

    let graph = load_installed_module_graph(&config_dir.join("module.json")).unwrap();
    assert!(graph.module("@me/panel").unwrap().enabled);
    assert!(!graph.module("@me/settings").unwrap().enabled);

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn parallel_discovered_manifest_loading_preserves_directory_order() {
    let root = temp_dir("parallel-manifest-order");
    let modules_dir = root.join("modules");
    let ids = ["gamma", "alpha", "beta"];
    for id in ids {
        let module_dir = modules_dir.join(id);
        fs::create_dir_all(&module_dir).unwrap();
        fs::write(
            module_dir.join("module.json"),
            format!(
                r#"{{
  "name": "@me/{id}",
  "version": "0.1.0",
  "mesh": {{
    "apiVersion": "0.1",
    "kind": "ui",
    "entry": "src/main.mesh"
  }}
}}"#
            ),
        )
        .unwrap();
    }

    let module_dirs = discover_module_dirs(&modules_dir);
    let serial = load_discovered_module_manifests_serial(&module_dirs).unwrap();
    let parallel = load_discovered_module_manifests(&module_dirs).unwrap();
    let serial_ids = serial
        .iter()
        .map(|(_, loaded)| loaded.manifest.name.as_str())
        .collect::<Vec<_>>();
    let parallel_ids = parallel
        .iter()
        .map(|(_, loaded)| loaded.manifest.name.as_str())
        .collect::<Vec<_>>();

    assert_eq!(serial_ids, parallel_ids);
    assert_eq!(parallel_ids, vec!["@me/alpha", "@me/beta", "@me/gamma"]);

    fs::remove_dir_all(root).unwrap();
}

fn write_frontend(modules_dir: &std::path::Path, dir: &str, id: &str) {
    let module_dir = modules_dir.join(dir);
    fs::create_dir_all(&module_dir).unwrap();
    fs::write(
        module_dir.join("module.json"),
        format!(
            r#"{{"name":"{id}","version":"0.1.0",
                "mesh":{{"apiVersion":"0.1","kind":"ui","entry":"src/main.mesh"}}}}"#
        ),
    )
    .unwrap();
}

#[test]
fn an_invalid_or_unreadable_module_is_isolated_not_fatal() {
    use std::os::unix::fs::PermissionsExt;

    let root = temp_dir("isolated-modules");
    let modules_dir = root.join("modules");
    write_frontend(&modules_dir, "alpha", "@me/alpha");
    write_frontend(&modules_dir, "beta", "@me/beta");
    let broken = modules_dir.join("broken");
    fs::create_dir_all(&broken).unwrap();
    fs::write(broken.join("module.json"), "{ \"name\": ").unwrap();
    let locked = modules_dir.join("locked");
    write_frontend(&modules_dir, "locked/gamma", "@me/gamma");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    fs::write(
        root.join("module.json"),
        r#"{"name":"@me/config","version":"0.1.0",
            "mesh":{"schemaVersion":1,"modulesDir":"modules","modules":{}}}"#,
    )
    .unwrap();

    let graph = load_installed_module_graph(&root.join("module.json"));
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    let graph = graph.expect("one bad module must not abort the graph");

    assert!(
        graph
            .module("@me/alpha")
            .is_some_and(|module| module.enabled)
    );
    assert!(
        graph
            .module("@me/beta")
            .is_some_and(|module| module.enabled)
    );
    let isolated = graph
        .diagnostics()
        .iter()
        .map(|diagnostic| (diagnostic.module_id.as_str(), diagnostic.status.as_str()))
        .filter(|(_, status)| status.starts_with("module_"))
        .collect::<Vec<_>>();
    assert!(
        isolated.contains(&("broken", "module_manifest_invalid")),
        "{isolated:?}"
    );
    // Running as root can read a 0o000 directory; only assert when it can't.
    if fs::read_dir(&locked).is_err() {
        assert!(
            isolated.contains(&("locked", "module_discovery_failed")),
            "{isolated:?}"
        );
    }

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_module_mid_edit_keeps_its_last_valid_manifest() {
    let root = temp_dir("retained-manifest");
    let modules_dir = root.join("modules");
    write_frontend(&modules_dir, "alpha", "@me/alpha");
    write_frontend(&modules_dir, "beta", "@me/beta");
    fs::write(
        root.join("module.json"),
        r#"{"name":"@me/config","version":"0.1.0",
            "mesh":{"schemaVersion":1,"modulesDir":"modules","modules":{}}}"#,
    )
    .unwrap();
    let graph_path = root.join("module.json");
    let previous = load_installed_module_graph(&graph_path).unwrap();

    // A half-typed edit: the file no longer parses.
    fs::write(modules_dir.join("beta/module.json"), "{ \"name\": \"@me/be").unwrap();
    let retained = load_installed_module_graph_retaining(&graph_path, None, &previous)
        .expect("an invalid manifest must not abort the reload");
    assert_eq!(
        retained
            .module("@me/beta")
            .map(|module| (module.manifest.name.clone(), module.manifest_path.clone())),
        previous
            .module("@me/beta")
            .map(|module| (module.manifest.name.clone(), module.manifest_path.clone())),
        "the module keeps the manifest it had before the edit"
    );
    assert!(
        retained
            .module("@me/beta")
            .is_some_and(|module| module.enabled)
    );
    assert!(retained.diagnostics().iter().any(|diagnostic| {
        diagnostic.module_id == "@me/beta" && diagnostic.status == "module_manifest_retained"
    }));

    // Without a previous graph (a cold start) the module is isolated.
    let cold = load_installed_module_graph(&graph_path).unwrap();
    assert!(cold.module("@me/beta").is_none());

    // Fixing the file picks up the new manifest and clears the diagnostic.
    write_frontend(&modules_dir, "beta", "@me/beta");
    let fixed = load_installed_module_graph_retaining(&graph_path, None, &retained).unwrap();
    assert!(fixed.module("@me/beta").is_some());
    assert!(
        !fixed
            .diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.status == "module_manifest_retained")
    );

    fs::remove_dir_all(root).unwrap();
}

/// A module update that declares a runtime revision above this binary's, and
/// uses a `kind` this binary cannot parse.
fn write_update_for_a_newer_runtime(modules_dir: &std::path::Path, dir: &str, id: &str) -> u32 {
    let required = RUNTIME_REVISION + 1;
    fs::write(
        modules_dir.join(dir).join("module.json"),
        format!(
            r#"{{"name":"{id}","version":"0.2.0",
                "mesh":{{"apiVersion":"0.1","minRuntime":{required},"kind":"hologram"}}}}"#
        ),
    )
    .unwrap();
    required
}

#[test]
fn an_update_for_a_newer_runtime_keeps_the_loaded_version() {
    let root = temp_dir("runtime-held");
    let modules_dir = root.join("modules");
    write_frontend(&modules_dir, "alpha", "@me/alpha");
    write_frontend(&modules_dir, "beta", "@me/beta");
    fs::write(
        root.join("module.json"),
        r#"{"name":"@me/config","version":"0.1.0",
            "mesh":{"schemaVersion":1,"modulesDir":"modules","modules":{}}}"#,
    )
    .unwrap();
    let graph_path = root.join("module.json");
    let previous = load_installed_module_graph(&graph_path).unwrap();
    assert!(previous.runtime_incompatibilities().is_empty());

    let required = write_update_for_a_newer_runtime(&modules_dir, "beta", "@me/beta");
    // The update's source changed too; the hold does not depend on it.
    fs::create_dir_all(modules_dir.join("beta/src")).unwrap();
    fs::write(modules_dir.join("beta/src/main.mesh"), "<template></template>").unwrap();

    let held = load_installed_module_graph_retaining(&graph_path, None, &previous).unwrap();
    assert_eq!(
        held.module("@me/beta")
            .map(|module| module.manifest.version.as_str()),
        Some("0.1.0"),
        "the graph keeps the version it had loaded"
    );
    assert_eq!(
        held.runtime_incompatibilities(),
        [RuntimeIncompatibility {
            module_id: "@me/beta".into(),
            manifest_path: modules_dir.join("beta/module.json"),
            required_revision: required,
            hold: RuntimeHold::Held,
        }]
    );
    assert!(held.runtime_hold("@me/beta").is_some());
    assert!(held.runtime_hold("@me/alpha").is_none());
    assert!(previous.diff(&held).is_empty(), "the held module is unchanged");
    assert!(!previous.affects_active_composition(&held));
    assert_ne!(previous.revision(), held.revision());
    assert!(held.diagnostics().iter().any(|diagnostic| {
        diagnostic.module_id == "@me/beta" && diagnostic.status == "module_runtime_held"
    }));

    // A later reload still holds it: the held graph is the next `previous`.
    let again = load_installed_module_graph_retaining(&graph_path, None, &held).unwrap();
    assert_eq!(again.runtime_incompatibilities(), held.runtime_incompatibilities());
    assert_eq!(again.revision(), held.revision());
    assert!(!held.affects_active_composition(&again));

    // A process that never loaded the earlier version leaves the module out.
    let cold = load_installed_module_graph(&graph_path).unwrap();
    assert!(cold.module("@me/beta").is_none());
    assert!(cold.module("@me/alpha").is_some());
    assert_eq!(cold.runtime_incompatibilities()[0].hold, RuntimeHold::Excluded);
    assert!(cold.runtime_hold("@me/beta").is_none());
    assert!(cold.diagnostics().iter().any(|diagnostic| {
        diagnostic.module_id == "@me/beta" && diagnostic.status == "module_runtime_incompatible"
    }));

    // An update this binary can run replaces the held version.
    write_frontend(&modules_dir, "beta", "@me/beta");
    let compatible = load_installed_module_graph_retaining(&graph_path, None, &held).unwrap();
    assert!(compatible.runtime_incompatibilities().is_empty());
    assert!(compatible.module("@me/beta").is_some());

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn an_explicit_module_update_for_a_newer_runtime_is_held_or_left_out() {
    let root = temp_dir("runtime-held-explicit");
    let modules_dir = root.join("modules");
    write_frontend(&modules_dir, "alpha", "@me/alpha");
    fs::write(
        root.join("module.json"),
        r#"{"name":"@me/config","version":"0.1.0","mesh":{"schemaVersion":1,
            "modulesDir":"modules",
            "modules":{"@me/alpha":{"kind":"ui","path":"alpha","enabled":true}}}}"#,
    )
    .unwrap();
    let graph_path = root.join("module.json");
    let previous = load_installed_module_graph(&graph_path).unwrap();

    write_update_for_a_newer_runtime(&modules_dir, "alpha", "@me/alpha");
    let held = load_installed_module_graph_retaining(&graph_path, None, &previous).unwrap();
    assert!(held.module("@me/alpha").is_some_and(|module| module.enabled));
    assert_eq!(held.runtime_incompatibilities()[0].hold, RuntimeHold::Held);

    let cold = load_installed_module_graph(&graph_path).unwrap();
    assert!(cold.module("@me/alpha").is_none());
    assert_eq!(cold.runtime_incompatibilities()[0].hold, RuntimeHold::Excluded);

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_profile_whose_composition_needs_a_newer_runtime_names_the_requirement() {
    let root = temp_dir("runtime-composition");
    let desk = root.join("modules/desk");
    fs::create_dir_all(&desk).unwrap();
    fs::create_dir_all(root.join("profiles")).unwrap();
    fs::write(
        root.join("module.json"),
        r#"{"name":"@me/config","version":"0.1.0",
            "mesh":{"schemaVersion":1,"modulesDir":"modules","modules":{}}}"#,
    )
    .unwrap();
    fs::write(root.join("active-profile"), "desk\n").unwrap();
    fs::write(
        root.join("profiles/desk.json"),
        r#"{"schemaVersion":3,"from":{"module":"@me/desk"}}"#,
    )
    .unwrap();
    let graph_path = root.join("module.json");

    assert!(matches!(
        load_installed_module_graph(&graph_path),
        Err(ModuleManifestError::MissingComposition { module_id }) if module_id == "@me/desk"
    ));

    let needed = write_update_for_a_newer_runtime(&root.join("modules"), "desk", "@me/desk");
    assert!(matches!(
        load_installed_module_graph(&graph_path),
        Err(ModuleManifestError::RuntimeTooOld { module_id, required, .. })
            if module_id == "@me/desk" && required == needed
    ));

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_manifest_states_the_runtime_revision_it_needs() {
    let manifest = |min_runtime: u32| {
        format!(
            r#"{{"name":"@me/alpha","version":"0.1.0",
                "mesh":{{"apiVersion":"0.1","minRuntime":{min_runtime},"kind":"ui"}}}}"#
        )
    };
    let current = ModuleManifest::from_json_str(&manifest(RUNTIME_REVISION)).unwrap();
    assert_eq!(current.mesh.min_runtime, Some(RUNTIME_REVISION));

    let error = ModuleManifest::from_json_str(&manifest(RUNTIME_REVISION + 3)).unwrap_err();
    assert!(
        matches!(
            &error,
            ModuleManifestError::RuntimeTooOld { module_id, required, available, .. }
                if module_id == "@me/alpha"
                    && *required == RUNTIME_REVISION + 3
                    && *available == RUNTIME_REVISION
        ),
        "{error}"
    );
    assert!(matches!(
        ModuleManifest::from_json_str(&manifest(0)),
        Err(ModuleManifestError::Validation(message)) if message.contains("minRuntime")
    ));
}

#[test]
fn an_explicit_module_mid_edit_keeps_its_last_valid_manifest_and_decisions() {
    let root = temp_dir("retained-explicit");
    let modules_dir = root.join("modules");
    write_frontend(&modules_dir, "alpha", "@me/alpha");
    fs::write(
        root.join("module.json"),
        r#"{"name":"@me/config","version":"0.1.0","mesh":{"schemaVersion":1,
            "modulesDir":"modules",
            "modules":{"@me/alpha":{"kind":"ui","path":"alpha","enabled":true}}}}"#,
    )
    .unwrap();
    let graph_path = root.join("module.json");
    let previous = load_installed_module_graph(&graph_path).unwrap();

    fs::write(modules_dir.join("alpha/module.json"), "not json").unwrap();
    let retained = load_installed_module_graph_retaining(&graph_path, None, &previous)
        .expect("an invalid explicit module keeps its last manifest");
    assert!(
        retained
            .module("@me/alpha")
            .is_some_and(|module| module.enabled)
    );
    assert!(retained.diagnostics().iter().any(|diagnostic| {
        diagnostic.module_id == "@me/alpha" && diagnostic.status == "module_manifest_retained"
    }));

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn an_invalid_explicit_module_drops_only_itself_and_decisions_naming_it() {
    let root = temp_dir("isolated-explicit");
    let modules_dir = root.join("modules");
    write_frontend(&modules_dir, "alpha", "@me/alpha");
    let broken = modules_dir.join("broken");
    fs::create_dir_all(&broken).unwrap();
    fs::write(broken.join("module.json"), "not json").unwrap();
    fs::write(
        root.join("module.json"),
        r#"{"name":"@me/config","version":"0.1.0","mesh":{"schemaVersion":1,
            "modulesDir":"modules",
            "modules":{
              "@me/alpha":{"kind":"ui","path":"alpha","enabled":true},
              "@me/broken":{"kind":"backend","path":"broken","enabled":true}},
            "providers":{"mesh.audio":"@me/broken"}}}"#,
    )
    .unwrap();

    let graph = load_installed_module_graph(&root.join("module.json"))
        .expect("an invalid explicit module is isolated");
    assert!(graph.module("@me/alpha").is_some());
    assert!(graph.module("@me/broken").is_none());
    assert!(graph.diagnostics().iter().any(|diagnostic| {
        diagnostic.module_id == "@me/broken" && diagnostic.status == "module_manifest_invalid"
    }));

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn retained_manifests_require_unchanged_source_and_identity_in_both_discovery_modes() {
    for explicit in [false, true] {
        let root = temp_dir("retained-source-identity");
        let modules = root.join("modules");
        write_frontend(&modules, "alpha", "@me/alpha");
        let inventory = if explicit {
            serde_json::json!({"@me/alpha":{"kind":"ui","path":"alpha"}})
        } else {
            serde_json::json!({})
        };
        let graph_path = root.join("module.json");
        fs::write(&graph_path, serde_json::json!({"name":"@me/config","version":"1","mesh":{"modulesDir":"modules","modules":inventory}}).to_string()).unwrap();
        let original = load_installed_module_graph(&graph_path).unwrap();
        for filename in ["new.luau", "assets/new.json"] {
            let added = modules.join("alpha").join(filename);
            fs::create_dir_all(added.parent().unwrap()).unwrap();
            fs::write(&added, "new content").unwrap();
            fs::write(modules.join("alpha/module.json"), "{").unwrap();
            let changed =
                load_installed_module_graph_retaining(&graph_path, None, &original).unwrap();
            assert!(changed.module("@me/alpha").is_none());
            fs::remove_file(added).unwrap();
        }
        fs::write(modules.join("alpha/module.json"), "{").unwrap();
        fs::write(
            modules.join("alpha/main.mesh"),
            "<template><text>changed</text></template>",
        )
        .unwrap();
        let changed = load_installed_module_graph_retaining(&graph_path, None, &original).unwrap();
        assert!(changed.module("@me/alpha").is_none());
        write_frontend(&modules, "alpha", "@me/alpha");
        let original = load_installed_module_graph(&graph_path).unwrap();
        fs::write(
            modules.join("alpha/module.json"),
            r#"{"name":"@me/replacement","version":"1","mesh":{"kind":"invalid"}}"#,
        )
        .unwrap();
        let renamed = load_installed_module_graph_retaining(&graph_path, None, &original).unwrap();
        assert!(renamed.module("@me/alpha").is_none());
        assert!(renamed.module("@me/replacement").is_none());
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn a_malformed_detached_signature_rejects_only_its_own_module() {
    let root = temp_dir("malformed-detached-signature");
    let config_dir = root.join("config");
    let modules_dir = root.join("modules");
    fs::create_dir_all(&config_dir).unwrap();
    for (path, id) in [("panel", "@me/panel"), ("signed", "@me/signed")] {
        let module_dir = modules_dir.join(path);
        fs::create_dir_all(&module_dir).unwrap();
        fs::write(
            module_dir.join("module.json"),
            format!(
                r#"{{ "name": "{id}", "version": "0.1.0", "mesh": {{ "apiVersion": "0.1", "kind": "ui", "entry": "src/main.mesh" }} }}"#
            ),
        )
        .unwrap();
    }
    fs::write(modules_dir.join("signed").join(MODULE_SIGNATURE_FILE), "{ not json").unwrap();
    fs::write(
        config_dir.join("module.json"),
        r#"{ "name": "@me/config", "version": "0.1.0", "mesh": { "schemaVersion": 1, "modulesDir": "../modules" } }"#,
    )
    .unwrap();

    let graph = load_installed_module_graph(&config_dir.join("module.json")).unwrap();

    assert!(graph.module("@me/panel").unwrap().enabled);
    assert!(!graph.module("@me/signed").unwrap().enabled);
    assert!(
        graph
            .diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.module_id == "@me/signed"),
        "{:?}",
        graph.diagnostics()
    );

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn contribution_indexing_reads_entrypoint_props_within_the_source_budget() {
    let props_graph = |padding: usize| {
        let root = temp_dir("entrypoint-props-budget");
        let config_dir = root.join("config");
        let panel = root.join("modules/panel");
        fs::create_dir_all(&config_dir).unwrap();
        fs::create_dir_all(panel.join("src")).unwrap();
        fs::write(
            panel.join("module.json"),
            r#"{ "name": "@me/panel", "version": "0.1.0", "mesh": { "apiVersion": "0.1", "kind": "ui", "entry": "src/main.mesh", "surface": { "anchor": "top" } } }"#,
        )
        .unwrap();
        fs::write(
            panel.join("src/main.mesh"),
            format!(
                "<props>{{ gap = {{ type = \"number\", default = 4 }} }}</props><template><box /></template>{}",
                " ".repeat(padding)
            ),
        )
        .unwrap();
        fs::write(
            config_dir.join("module.json"),
            r#"{ "name": "@me/config", "version": "0.1.0", "mesh": { "schemaVersion": 1, "modulesDir": "../modules" } }"#,
        )
        .unwrap();
        let graph = load_installed_module_graph(&config_dir.join("module.json")).unwrap();
        let derived = graph
            .settings_schemas()
            .iter()
            .any(|schema| schema.namespace == "@me/panel");
        fs::remove_dir_all(root).unwrap();
        derived
    };

    assert!(props_graph(0), "props should become the module's settings schema");
    assert!(!props_graph(1024 * 1024), "an oversized entrypoint is not read");
}

#[test]
fn discovery_skips_hidden_directories() {
    let root = temp_dir("hidden-module-dirs");
    let config_dir = root.join("config");
    fs::create_dir_all(&config_dir).unwrap();
    for (path, id) in [("@me/panel", "@me/panel"), ("@me/.panel.fork-staging-1-0", "@me/panel")] {
        let module_dir = root.join("modules").join(path);
        fs::create_dir_all(&module_dir).unwrap();
        fs::write(
            module_dir.join("module.json"),
            format!(
                r#"{{ "name": "{id}", "version": "0.1.0", "mesh": {{ "apiVersion": "0.1", "kind": "ui", "entry": "src/main.mesh" }} }}"#
            ),
        )
        .unwrap();
    }
    fs::write(
        config_dir.join("module.json"),
        r#"{ "name": "@me/config", "version": "0.1.0", "mesh": { "schemaVersion": 1, "modulesDir": "../modules" } }"#,
    )
    .unwrap();

    let graph = load_installed_module_graph(&config_dir.join("module.json")).unwrap();
    assert!(graph.module("@me/panel").unwrap().enabled);

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn unchanged_manifests_are_shared_between_loads_and_edits_are_not() {
    use std::sync::Arc;
    let root = temp_dir("shared-manifest-test");
    let path = root.join("module.json");
    let write = |description: &str| {
        fs::write(
            &path,
            format!(
                r#"{{ "name": "@me/contract", "version": "1.0.0", "description": "{description}", "mesh": {{ "apiVersion": "0.1", "kind": "library" }} }}"#
            ),
        )
        .unwrap();
    };
    let load = || load_module_manifest(&root).unwrap().manifest;

    write("first");
    let first = load();
    let again = load();
    assert!(Arc::ptr_eq(&first, &again));
    let identity = ModuleManifest::identity(&path, &first);
    assert_eq!(ModuleManifest::identity(&path, &again), identity);
    assert!(Arc::ptr_eq(
        &ModuleManifest::shared_runtime_manifest(&path, &first),
        &ModuleManifest::shared_runtime_manifest(&path, &again),
    ));

    // A holder that changes its manifest changes only its own copy.
    let mut own = Arc::clone(&first);
    Arc::make_mut(&mut own).version = "2.0.0".into();
    assert_ne!(ModuleManifest::identity(&path, &own), identity);
    let runtime = ModuleManifest::shared_runtime_manifest(&path, &own);
    assert_eq!(runtime.package.version, "2.0.0");
    assert_eq!(load().version, "1.0.0");

    write("second");
    let edited = load();
    assert_eq!(edited.description.as_deref(), Some("second"));
    assert_ne!(ModuleManifest::identity(&path, &edited), identity);
}

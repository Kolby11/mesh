use super::super::*;
use super::common::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn manifest(name: &str, kind: &str, mut mesh: Value) -> ModuleManifest {
    mesh["kind"] = json!(kind);
    mesh["apiVersion"] = json!("0.1");
    ModuleManifest::from_json_str(
        &json!({
            "name": name, "version": "1.0.0", "mesh": mesh
        })
        .to_string(),
    )
    .unwrap()
}

fn composition(name: &str, compose: Value) -> ModuleManifest {
    manifest(name, "composition", json!({ "compose": compose }))
}

fn backend(id: &str) -> ModuleManifest {
    manifest(
        id,
        "backend",
        json!({
            "entry": "main.luau",
            "implements": [{ "interface": "mesh.audio", "version": "1.0" }]
        }),
    )
}

fn profile() -> ShellProfile {
    ShellProfile::from_json_str(r#"{"schemaVersion":3,"from":{"module":"@me/desk"}}"#).unwrap()
}

#[test]
fn machine_host_is_optional_validated_and_removed_with_the_module() {
    let absent = RootModuleGraphManifest::from_json_str(r#"{"mesh":{}}"#).unwrap();
    assert!(absent.host.is_none());
    assert!(serde_json::to_value(absent).unwrap().get("host").is_none());
    let mut root =
        RootModuleGraphManifest::from_json_str(r#"{"mesh":{"host":"@me/host"}}"#).unwrap();
    assert_eq!(root.host.as_deref(), Some("@me/host"));
    root.remove_module_references("@me/other");
    assert_eq!(serde_json::to_value(&root).unwrap()["host"], "@me/host");
    root.remove_module_references("@me/host");
    assert!(root.host.is_none());
    let bad = RootModuleGraphManifest::from_json_str(r#"{"mesh":{"host":"../bad"}}"#).unwrap_err();
    assert!(bad.to_string().contains("mesh.host"), "{bad}");
}

#[test]
fn inherited_machine_defaults_lose_to_shell_then_sparse_profile_edits() {
    let base = composition(
        "@me/base",
        json!({
            "providers": {"mesh.audio":"@me/original"},
            "backgroundServices":["@me/watch"]
        }),
    );
    let machine = manifest(
        "@me/host",
        "composition",
        json!({
            "extends": "@me/base", "compose": {"providers":{"mesh.audio":"@me/builtin"}}
        }),
    );
    let mut desk = composition(
        "@me/desk",
        json!({
            "defaultHost":"@me/not-installed",
            "settings":{"shell":{"keyboard":{"key_priority":"asdf"}}}
        }),
    );
    let builtin = backend("@me/builtin");
    let shell = backend("@me/shell");
    let alternative = backend("@me/other");
    let watch = backend("@me/watch");
    let spare = backend("@me/spare");
    let mut profile = profile();
    let resolve = |profile: &ShellProfile, desk: &ModuleManifest| {
        resolve_composition_with_host(
            profile,
            Some("@me/host"),
            [
                &base,
                &machine,
                desk,
                &builtin,
                &shell,
                &alternative,
                &watch,
                &spare,
            ],
        )
        .unwrap()
    };
    let inherited = resolve(&profile, &desk);
    assert_eq!(inherited.host.as_deref(), Some("@me/host"));
    assert_eq!(inherited.source_module.as_deref(), Some("@me/desk"));
    assert_eq!(inherited.spec.providers["mesh.audio"], "@me/builtin");
    assert!(inherited.spec.background_services.contains("@me/watch"));
    desk.mesh
        .compose
        .as_mut()
        .unwrap()
        .providers
        .insert("mesh.audio".into(), "@me/shell".into());
    assert_eq!(
        resolve(&profile, &desk).spec.providers["mesh.audio"],
        "@me/shell"
    );
    profile
        .providers
        .insert("mesh.audio".into(), "@me/other".into());
    profile
        .remove_background_services
        .insert("@me/watch".into());
    profile.background_services.insert("@me/spare".into());
    let effective = resolve(&profile, &desk);
    assert_eq!(effective.spec.providers["mesh.audio"], "@me/other");
    assert!(!effective.spec.background_services.contains("@me/watch"));
    assert_eq!(
        effective.spec.settings["shell"]["keyboard"]["key_priority"],
        "asdf"
    );
    let manifests = [
        &base,
        &machine,
        &desk,
        &builtin,
        &shell,
        &alternative,
        &watch,
        &spare,
    ];
    let enabled = profile
        .active_module_ids_with_host(Some("@me/host"), manifests)
        .unwrap();
    for name in ["@me/base", "@me/host", "@me/desk", "@me/other", "@me/spare"] {
        assert!(enabled.contains(name), "{enabled:?}");
    }
    for name in ["@me/builtin", "@me/shell", "@me/watch"] {
        assert!(!enabled.contains(name), "{enabled:?}");
    }
    let mut root = root_with_modules(&[], &[], None);
    root.host = Some("@me/host".into());
    profile.apply_to_root(&mut root, &manifests).unwrap();
    assert_eq!(root.providers["mesh.audio"], "@me/other");
    assert!(root.capability_approvals.is_empty());
    assert_eq!(profile.providers.len(), 1);
    assert!(profile.settings.is_empty());
}

#[test]
fn existing_roots_use_the_derived_shells_nearest_fallback() {
    let base = composition("@me/base", json!({"defaultHost":"@me/missing"}));
    let desk = manifest(
        "@me/desk",
        "composition",
        json!({
            "extends":"@me/base", "compose":{"defaultHost":"@me/local"}
        }),
    );
    let local = composition("@me/local", json!({"providers":{"mesh.audio":"@me/audio"}}));
    let audio = backend("@me/audio");
    let mut profile = profile();
    let manifests = [&base, &desk, &local, &audio];
    let effective = resolve_composition(&profile, manifests).unwrap();
    assert_eq!(effective.host.as_deref(), Some("@me/local"));
    assert!(
        profile
            .active_module_ids(manifests)
            .unwrap()
            .contains("@me/audio")
    );
    profile
        .set_background_service_enabled("@me/audio", false, manifests)
        .unwrap();
    assert!(profile.remove_providers.contains("mesh.audio"));
    assert!(
        !profile
            .active_module_ids(manifests)
            .unwrap()
            .contains("@me/audio")
    );
    assert!(
        inherited_roots(&profile, [&desk, &base])
            .unwrap()
            .is_empty()
    );
}

#[test]
fn broken_references_and_host_cycles_name_the_selected_preset() {
    let desk = composition("@me/desk", json!({}));
    let loop_a = manifest(
        "@me/a",
        "composition",
        json!({"extends":"@me/b","compose":{}}),
    );
    let loop_b = manifest(
        "@me/b",
        "composition",
        json!({"extends":"@me/a","compose":{}}),
    );
    let audio = backend("@me/audio");
    let unrelated = composition("@me/bad", json!({"providers":{"mesh.power":"@me/audio"}}));
    let lost = composition("@me/lost", json!({"backgroundServices":["@me/gone"]}));
    for (host, expected) in [
        ("@me/missing", "not an installed composition"),
        ("@me/audio", "not an installed composition"),
        ("@me/a", "cycle"),
        ("@me/bad", "does not implement"),
        ("@me/lost", "not an installed backend"),
    ] {
        let result = resolve_composition_with_host(
            &profile(),
            Some(host),
            [&desk, &loop_a, &loop_b, &audio, &unrelated, &lost],
        );
        let error = result.unwrap_err().to_string();
        assert!(error.contains(host) && error.contains(expected), "{error}");
    }
    let mut repaired = profile();
    repaired
        .remove_background_services
        .insert("@me/gone".into());
    resolve_composition_with_host(&repaired, Some("@me/lost"), [&desk, &lost]).unwrap();
}

#[test]
fn a_host_cannot_smuggle_roots_settings_or_dependencies_through_a_base() {
    let desk = composition("@me/desk", json!({}));
    let host = manifest(
        "@me/host",
        "composition",
        json!({"extends":"@me/base","compose":{}}),
    );
    for properties in [
        json!({"compose":{"roots":{"@me/panel#main":{"module":"@me/panel"}}}}),
        json!({"compose":{"settings":{"shell":{"locale":"en"}}}}),
        json!({"compose":{"resources":{"theme":"@me/paint"}}}),
        json!({"compose":{"slots":{"mesh.test":{"order":["@me/panel"]}}}}),
        json!({"compose":{"defaultHost":"@me/missing"}}),
        json!({"compose":{"removeProviders":["mesh.audio"]}}),
        json!({"compose":{},"uses":{"modules":{"@me/panel":">=1"}}}),
        json!({"compose":{},"uses":{"optionalInterfaces":{"mesh.audio":">=1"}}}),
        json!({"compose":{},"uses":{"iconRequirements":{"required":["power"]}}}),
        json!({"compose":{},"experimental":{"layout":{"edge":"top"}}}),
    ] {
        let base = manifest("@me/base", "composition", properties);
        let error =
            resolve_composition_with_host(&profile(), Some("@me/host"), [&desk, &host, &base])
                .unwrap_err()
                .to_string();
        assert!(
            error.contains("host preset @me/base") && error.contains("only provider"),
            "{error}"
        );
    }
}

#[test]
fn only_a_host_aware_shell_may_start_a_sole_optional_service() {
    let desk = manifest(
        "@me/desk",
        "composition",
        json!({
            "compose":{"defaultHost":"@me/host"},
            "uses":{"optionalInterfaces":{"mesh.audio":">=1.0"}}
        }),
    );
    let host = composition("@me/host", json!({}));
    let contract = manifest(
        "@me/contract",
        "interface",
        json!({
            "interface":{"name":"mesh.audio","version":"1.0","contract":{}}
        }),
    );
    let audio = manifest(
        "@me/audio",
        "backend",
        json!({
            "entry":"main.luau",
            "uses":{"capabilities":[r#"exec.argv:wpctl:["status"]"#]},
            "implements":[{"interface":"mesh.audio","version":"1.0"}]
        }),
    );
    let other = backend("@me/other");
    let mut profile = profile();
    let manifests = [&desk, &host, &contract, &audio];
    let active = profile.active_module_ids(manifests).unwrap();
    assert!(
        active.contains("@me/audio") && active.contains("@me/contract"),
        "{active:?}"
    );
    let mut root = root_with_modules(&[], &[], None);
    profile.apply_to_root(&mut root, &manifests).unwrap();
    assert!(root.capability_approvals.is_empty());
    let mut incompatible = audio.clone();
    incompatible.mesh.implements[0].version = Some("2.0".into());
    let absent = profile
        .active_module_ids([&desk, &host, &contract, &incompatible])
        .unwrap();
    assert!(!absent.contains("@me/audio") && !absent.contains("@me/contract"));
    let missing = profile
        .active_module_ids([&desk, &host, &contract])
        .unwrap();
    assert!(!missing.contains("@me/audio"));
    let ambiguous = profile
        .active_module_ids([&desk, &host, &contract, &audio, &other])
        .unwrap();
    assert!(!ambiguous.contains("@me/audio") && !ambiguous.contains("@me/other"));
    let mut old = desk.clone();
    old.mesh.compose.as_mut().unwrap().default_host = None;
    let legacy = profile
        .active_module_ids_with_host(Some("@me/host"), [&old, &host, &contract, &audio])
        .unwrap();
    assert!(!legacy.contains("@me/audio"));
    let panel = manifest(
        "@me/panel",
        "ui",
        json!({
            "entry":"main.mesh", "uses":{"optionalInterfaces":{"mesh.audio":">=1.0"}}
        }),
    );
    let mut manual = ShellProfile::new();
    manual.add_root(&panel).unwrap();
    let passive = manual
        .active_module_ids_with_host(Some("@me/host"), [&panel, &host, &contract, &audio])
        .unwrap();
    assert!(!passive.contains("@me/audio"));
    profile.remove_providers.insert("mesh.audio".into());
    assert!(
        !profile
            .active_module_ids(manifests)
            .unwrap()
            .contains("@me/audio")
    );
    profile.remove_providers.clear();
    profile
        .remove_background_services
        .insert("@me/audio".into());
    assert!(
        !profile
            .active_module_ids(manifests)
            .unwrap()
            .contains("@me/audio")
    );
    profile
        .providers
        .insert("mesh.audio".into(), "@me/other".into());
    let explicit = profile
        .active_module_ids([&desk, &host, &contract, &audio, &other])
        .unwrap();
    assert!(explicit.contains("@me/other") && !explicit.contains("@me/audio"));
}

#[test]
fn an_unprofiled_root_keeps_its_explicit_provider_and_host_identity() {
    let mut loaded = audio_modules();
    let mut host = loaded_module(
        "@mesh/host",
        ModuleKind::Composition,
        MeshDependencies::default(),
        vec![],
        MeshContributes::default(),
    );
    std::sync::Arc::make_mut(&mut host.manifest).mesh.compose = Some(CompositionSpec {
        providers: BTreeMap::from([("mesh.audio".into(), "@mesh/pipewire-audio".into())]),
        ..Default::default()
    });
    loaded.push(host);
    let mut root = root_with_modules(
        &[
            ("@mesh/pipewire-audio", ModuleKind::Backend),
            ("@mesh/pulseaudio-audio", ModuleKind::Backend),
            ("@mesh/host", ModuleKind::Composition),
        ],
        &[],
        None,
    );
    root.host = Some("@mesh/host".into());
    let graph = InstalledModuleGraph::from_parts(root.clone(), loaded.clone()).unwrap();
    assert_eq!(graph.machine_host(), Some("@mesh/host"));
    assert_eq!(
        graph.active_provider("mesh.audio").unwrap().module_id,
        "@mesh/pipewire-audio"
    );
    root.providers
        .insert("mesh.audio".into(), "@mesh/pulseaudio-audio".into());
    let graph = InstalledModuleGraph::from_parts(root, loaded).unwrap();
    assert_eq!(
        graph.active_provider("mesh.audio").unwrap().module_id,
        "@mesh/pulseaudio-audio"
    );
}

#[test]
fn existing_service_id_opt_out_suppresses_a_machine_default_binding() {
    let desk = composition("@me/desk", json!({"defaultHost":"@me/linux"}));
    let host = composition("@me/linux", json!({"providers":{"mesh.audio":"@me/audio"}}));
    let audio = backend("@me/audio");
    let mut profile = profile();
    profile
        .remove_background_services
        .insert("@me/audio".into());
    let resolved = resolve_composition(&profile, [&host, &desk]).unwrap();
    assert!(resolved.spec.providers.is_empty());
    let manifests = [&host, &desk, &audio];
    assert!(
        !profile
            .active_module_ids(manifests)
            .unwrap()
            .contains("@me/audio")
    );
    profile
        .providers
        .insert("mesh.audio".into(), "@me/audio".into());
    assert!(
        profile
            .active_module_ids(manifests)
            .unwrap()
            .contains("@me/audio")
    );
}

#[test]
fn installing_a_preset_or_skipping_activation_cannot_replace_the_current_shell() {
    let dir = temp_dir("host-preset-install");
    let paths = ProfilePaths::from_root_graph(&dir.join("module.json")).unwrap();
    let mut root = root_with_modules(&[], &[], None);
    let desk = composition("@me/desk", json!({"defaultHost":"@me/absent"}));
    let host = composition("@me/linux", json!({"providers":{"mesh.audio":"@me/audio"}}));
    let audio = backend("@me/audio");
    let child = manifest(
        "@me/local",
        "composition",
        json!({"extends":"@me/linux","compose":{}}),
    );
    let derived = manifest(
        "@me/theme",
        "composition",
        json!({"extends":"@me/desk","compose":{"providers":{"mesh.audio":"@me/audio"}}}),
    );
    let manifests = [
        desk.clone(),
        host.clone(),
        audio,
        child.clone(),
        derived.clone(),
    ];
    let mut profile = profile();
    let error = profile.start_from(&child, &manifests).unwrap_err();
    assert!(error.to_string().contains("mesh.host"));
    assert_eq!(profile.from.as_ref().unwrap().module, "@me/desk");
    assert!(!derived.is_host_preset(&manifests));
    for (module, available_only) in [(&host, false), (&child, false), (&desk, true)] {
        let plan = InstallPlan::prepare(
            root.clone(),
            &paths,
            module,
            &manifests,
            Some("sample"),
            available_only,
        )
        .unwrap();
        assert!(!plan.activate_composition && plan.profile.is_none());
        assert!(plan.root.host.is_none());
    }
    root.host = Some("@me/linux".into());
    let plan =
        InstallPlan::prepare(root, &paths, &desk, &manifests, Some("sample"), false).unwrap();
    assert!(plan.activate_composition);
    let (id, selected) = plan.profile.unwrap();
    assert_eq!(id, "sample");
    assert_eq!(selected.from.unwrap().module, "@me/desk");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn shipped_shells_keep_the_same_activation_in_existing_roots_without_a_host() {
    let graph = load_installed_module_graph(shipped_graph_path()).unwrap();
    let host = graph.machine_host().unwrap();
    let manifests = graph
        .modules()
        .into_iter()
        .map(|node| node.manifest.as_ref())
        .collect::<Vec<_>>();
    let mut shells = 0;
    for desk in manifests
        .iter()
        .copied()
        .filter(|module| module.mesh.kind == ModuleKind::Composition && module.name != host)
    {
        let mut profile = profile();
        profile.from.as_mut().unwrap().module = desk.name.clone();
        let fallback = resolve_composition(&profile, manifests.iter().copied()).unwrap();
        assert_eq!(fallback.host.as_deref(), Some(host), "{}", desk.name);
        let explicit = profile
            .active_module_ids_with_host(Some(host), manifests.iter().copied())
            .unwrap();
        assert!(explicit.contains(host));
        let inherited = profile
            .active_module_ids(manifests.iter().copied())
            .unwrap();
        assert_eq!(explicit, inherited, "{}", desk.name);
        shells += 1;
    }
    assert!(shells > 1);
}

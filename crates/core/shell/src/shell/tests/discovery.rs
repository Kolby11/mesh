use super::common::*;
use super::*;

#[test]
fn shell_tests_default_to_in_memory_presentation() {
    let shell = Shell::new();
    assert!(!shell.presentation_engine.supports_blocking_dispatch());
    assert!(shell.presentation_engine.popup_supported());
}

#[test]
fn shell_module_manifest_discovery_is_deterministic_and_stops_at_module_roots() {
    let first_root = tempfile::tempdir().unwrap();
    let second_root = tempfile::tempdir().unwrap();
    write_shell_discovery_manifest(&first_root.path().join("zeta"), "@test/zeta", 0);
    write_shell_discovery_manifest(&first_root.path().join("alpha"), "@test/alpha", 0);
    write_shell_discovery_manifest(
        &first_root.path().join("alpha/nested/ignored"),
        "@test/ignored",
        0,
    );
    write_shell_discovery_manifest(&second_root.path().join("beta"), "@test/beta", 0);

    let roots = vec![
        second_root.path().to_path_buf(),
        first_root.path().to_path_buf(),
    ];
    let discovered = discover_shell_module_manifest_dirs(&roots);
    let relative = discovered
        .iter()
        .map(|path| {
            if let Ok(path) = path.strip_prefix(second_root.path()) {
                format!("second/{}", path.display())
            } else {
                format!(
                    "first/{}",
                    path.strip_prefix(first_root.path()).unwrap().display()
                )
            }
        })
        .collect::<Vec<_>>();

    assert_eq!(relative, vec!["second/beta", "first/alpha", "first/zeta"]);
}

#[cfg(unix)]
#[test]
fn shell_module_manifest_discovery_does_not_follow_directory_symlinks() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    write_shell_discovery_manifest(&outside.path().join("outside"), "@test/outside", 0);
    std::os::unix::fs::symlink(
        outside.path().join("outside"),
        root.path().join("linked-module"),
    )
    .unwrap();

    let discovered = discover_shell_module_manifest_dirs(&[root.path().to_path_buf()]);

    assert!(discovered.is_empty());
}

#[test]
fn invalid_icon_pack_assets_are_rejected_before_binding_creation() {
    let module = tempfile::tempdir().unwrap();
    std::fs::write(
        module.path().join("codepoints.json"),
        r#"{"settings":"\uE000"}"#,
    )
    .unwrap();
    std::fs::write(module.path().join("icons.ttf"), b"not a font").unwrap();
    let section = mesh_core_module::manifest::IconPackSection {
        id: "broken".into(),
        requires: mesh_core_module::manifest::IconPackRequires {
            fonts: vec![mesh_core_module::manifest::IconPackFontRequirement {
                alias: "icons".into(),
                family: "Broken Icons".into(),
                file: Some("icons.ttf".into()),
                version: None,
                glyph_map: Some("codepoints.json".into()),
            }],
            themes: Vec::new(),
        },
        mappings: std::collections::HashMap::from([(
            "settings".into(),
            mesh_core_module::manifest::IconMappingTarget {
                target: "icons/settings".into(),
                multicolor: false,
            },
        )]),
        ..Default::default()
    };

    let error = super::super::prepare_icon_pack_bindings("@test/broken", module.path(), &section)
        .unwrap_err();
    assert!(error.contains("invalid font"), "unexpected error: {error}");
}

#[test]
fn oversized_icon_pack_metadata_is_rejected_before_preparation() {
    let module = tempfile::tempdir().unwrap();
    let mappings = (0..=mesh_core_icon::MAX_ICON_PACK_MAPPINGS)
        .map(|index| {
            (
                format!("icon-{index}"),
                mesh_core_module::manifest::IconMappingTarget::from(format!(
                    "hicolor/icon-{index}"
                )),
            )
        })
        .collect();
    let section = mesh_core_module::manifest::IconPackSection {
        id: "bounded".into(),
        mappings,
        ..Default::default()
    };

    let error = super::super::prepare_icon_pack_bindings("@test/bounded", module.path(), &section)
        .unwrap_err();
    assert!(error.contains("mapping"), "unexpected error: {error}");
}

#[test]
fn cancelled_icon_pack_preparation_never_returns_bindings() {
    let module = tempfile::tempdir().unwrap();
    let cancellation = mesh_core_resources::ResourcePreparationToken::new();
    cancellation.cancel();

    let error = super::super::prepare_icon_pack_bindings_with_cancellation(
        "@test/cancelled",
        module.path(),
        &mesh_core_module::manifest::IconPackSection::default(),
        &cancellation,
    )
    .unwrap_err();
    assert_eq!(error, "resource preparation cancelled");
}

#[test]
fn resource_preparation_job_cancels_and_polls_without_blocking_the_caller() {
    let lease = mesh_core_resources::ResourcePreparationCoordinator::default().begin();
    let token = lease.token().clone();
    let worker = std::thread::spawn(move || {
        while !token.is_cancelled() {
            std::thread::yield_now();
        }
        Err(crate::shell::ShellRunError::FrontendComposition {
            message: "resource preparation cancelled".into(),
        })
    });
    let mut job = super::super::discovery::ResourcePreparationJob::from_test_worker(worker, lease);

    assert!(!job.is_finished());
    job.cancel();
    let result = (0..1_000).find_map(|_| {
        let result = job.try_wait();
        if result.is_none() {
            std::thread::yield_now();
        }
        result
    });
    assert!(matches!(
        result,
        Some(Err(crate::shell::ShellRunError::FrontendComposition { message }))
            if message == "resource preparation cancelled"
    ));
    job.retire();
}

#[test]
fn dropping_a_resource_preparation_job_does_not_wait_for_its_worker() {
    let coordinator = mesh_core_resources::ResourcePreparationCoordinator::default();
    let lease = coordinator.begin();
    let generation = lease.generation();
    let token = lease.token().clone();
    let (finish, finished) = std::sync::mpsc::channel::<()>();
    let (stopped, worker_stopped) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        // Bounds the wait, so a drop that joined fails instead of hanging.
        let released = finished.recv_timeout(Duration::from_secs(5)).is_ok();
        stopped.send((released, token.is_cancelled())).unwrap();
        Err(crate::shell::ShellRunError::FrontendComposition {
            message: "resource preparation cancelled".into(),
        })
    });
    drop(super::super::discovery::ResourcePreparationJob::from_test_worker(worker, lease));
    assert!(!coordinator.is_current(generation));
    finish.send(()).expect("the worker is still running");
    assert_eq!(worker_stopped.recv().unwrap(), (true, true));
}

#[test]
fn panicking_resource_preparation_worker_retires_generation() {
    let coordinator = mesh_core_resources::ResourcePreparationCoordinator::default();
    let lease = coordinator.begin();
    let generation = lease.generation();
    let worker = std::thread::spawn(
        || -> Result<super::super::discovery::PreparedResourceSnapshot, crate::shell::ShellRunError> {
            panic!("test resource preparation worker panic");
        },
    );
    let mut job = super::super::discovery::ResourcePreparationJob::from_test_worker(worker, lease);

    let error = match job.wait() {
        Ok(_) => panic!("panicking worker unexpectedly returned a resource candidate"),
        Err(error) => error,
    };
    assert!(matches!(
        error,
        crate::shell::ShellRunError::FrontendComposition { message }
            if message == "resource preparation worker panicked"
    ));
    assert!(!coordinator.is_current(generation));
}

#[test]
fn font_registry_publishes_role_and_qualified_theme_tokens() {
    let mut registry = mesh_core_resources::FontRegistry::new(["Inter".into()]);
    registry
        .replace(
            vec![mesh_core_resources::FontPackBindings {
                module_id: "@test/fonts".into(),
                pack_id: "default".into(),
                required_families: Vec::new(),
                covers: std::collections::BTreeMap::new(),
                mappings: std::collections::BTreeMap::from([("body".into(), "Inter".into())]),
                faces: Vec::new(),
            }],
            vec!["@test/fonts".into()],
        )
        .unwrap();
    let mut theme = mesh_core_theme::default_theme();
    super::super::discovery::apply_font_registry_tokens(&mut theme, &registry);

    assert_eq!(
        theme.token("font.body"),
        Some(&mesh_core_theme::TokenValue::String("Inter".into()))
    );
    assert_eq!(
        theme.token("mesh.font.default.body"),
        Some(&mesh_core_theme::TokenValue::String("Inter".into()))
    );
}

#[test]
fn replacement_icon_pack_shares_only_identical_validated_font_bytes() {
    use std::sync::{Arc, Mutex};

    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../modules/icon-packs/material-symbols");
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(source.join("module.json")).unwrap()).unwrap();
    let section = serde_json::from_value(manifest["mesh"]["contributes"]["icons"][0].clone())
        .unwrap();
    let module = tempfile::tempdir().unwrap();
    std::fs::create_dir(module.path().join("assets")).unwrap();
    let font = module.path().join("assets/MaterialSymbolsRounded.ttf");
    std::fs::copy(source.join("assets/MaterialSymbolsRounded.ttf"), &font).unwrap();
    std::fs::copy(source.join("codepoints.json"), module.path().join("codepoints.json")).unwrap();
    let catalog = Arc::new(mesh_core_resources::SystemResourceCatalog::empty());
    let registry = Arc::new(Mutex::new(
        mesh_core_icon::IconRegistry::from_catalog(catalog.clone()).unwrap(),
    ));
    let prepare = || {
        super::super::prepare_icon_pack_bindings_with_catalog(
            "@mesh/icons-material-symbols",
            module.path(),
            &section,
            &catalog,
            Some(&registry),
            &mesh_core_resources::ResourcePreparationToken::new(),
        )
    };
    let initial = prepare().unwrap();
    let original = initial.font_aliases["ms"].prepared_font.clone().unwrap();
    assert!(
        original.is_mapped(),
        "module fonts are mapped, not copied to the heap"
    );
    registry.lock().unwrap().set_icon_pack(initial);
    let next = prepare().unwrap();
    assert!(original.ptr_eq(next.font_aliases["ms"].prepared_font.as_ref().unwrap()));

    let mut changed = original.to_vec();
    changed.extend_from_slice(&[0; 4]);
    std::fs::write(&font, &changed).unwrap();
    let updated = prepare().unwrap();
    assert_eq!(
        updated.font_aliases["ms"].prepared_font.as_deref().unwrap(),
        changed.as_slice()
    );
    std::fs::write(&font, b"broken replacement").unwrap();
    assert!(prepare().unwrap_err().contains("invalid font"));
}

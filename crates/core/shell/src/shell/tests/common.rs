use super::*;
use mesh_core_backend::BackendIdentity;

pub(super) static SETTINGS_ENV_LOCK: Mutex<()> = Mutex::new(());

/// Serialize the tests that mutate process-wide settings environment variables.
///
/// The lock guards `()`, so a panic under it leaves nothing inconsistent —
/// recovering from poisoning keeps one genuine failure from re-reporting itself
/// as unrelated failures in every test that takes the lock afterwards.
pub(in crate::shell) fn settings_env_lock() -> std::sync::MutexGuard<'static, ()> {
    SETTINGS_ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Test-only copy-on-write helpers for preparing a complete catalog before it
/// is published. Production code has no additive registry mutation path.
pub(super) trait TestInterfaceCatalogExt {
    fn register_contract(&self, contract: mesh_core_service::InterfaceContract);
    fn register(&self, provider: InterfaceProvider);
}

impl TestInterfaceCatalogExt for ResolvedServiceCatalogHandle {
    fn register_contract(&self, contract: mesh_core_service::InterfaceContract) {
        let mut catalog = self.resolved_catalog().to_builder();
        catalog.register_contract(contract);
        self.publish(catalog);
    }

    fn register(&self, provider: InterfaceProvider) {
        let mut catalog = self.resolved_catalog().to_builder();
        catalog.register_provider(provider);
        self.publish(catalog);
    }
}

pub(super) struct EnvGuard {
    pub(super) key: &'static str,
    pub(super) old: Option<String>,
}

impl EnvGuard {
    pub(super) fn set(key: &'static str, value: &std::path::Path) -> Self {
        let old = std::env::var(key).ok();
        unsafe {
            std::env::set_var(key, value);
        }
        Self { key, old }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        unsafe {
            match &self.old {
                Some(value) => std::env::set_var(self.key, value),
                None => std::env::remove_var(self.key),
            }
        }
    }
}

pub(super) fn node(tag: &str, x: f32, y: f32, width: f32, height: f32) -> WidgetNode {
    let mut node = WidgetNode::new(tag);
    node.layout = LayoutRect {
        x,
        y,
        width,
        height,
    };
    node
}

pub(super) fn minimal_manifest(id: &str) -> Manifest {
    Manifest {
        package: ModuleSection {
            id: id.to_string(),
            name: None,
            version: "0.1.0".into(),
            module_type: ModuleType::Surface,
            api_version: "0.1".into(),
            license: None,
            description: None,
            authors: Vec::new(),
            repository: None,
        },
        compatibility: CompatibilitySection::default(),
        dependencies: DependenciesSection::default(),
        capabilities: CapabilitiesSection::default(),
        entrypoints: EntrypointsSection::default(),
        accessibility: None,
        keybinds: mesh_core_module::KeybindsSection::default(),
        actions: Default::default(),
        i18n: None,
        theme: None,
        service: None,
        provides: Vec::new(),
        interface: None,
        interfaces: Vec::new(),
        extensions: Vec::new(),
        exports: ExportsSection::default(),
        hosted_extension_points: HashMap::new(),
        extension_point_contributions: HashMap::new(),
        assets: None,
        icons: None,
        icon_pack: None,
        icon_requirements: mesh_core_module::IconRequirementsSection::default(),
        translations: HashMap::new(),
        surface_layout: None,
    }
}

pub(super) fn minimal_backend_manifest(id: &str, entrypoint: Option<&str>) -> Manifest {
    let mut manifest = minimal_manifest(id);
    manifest.package.module_type = ModuleType::Backend;
    manifest.entrypoints.main = entrypoint.map(str::to_string);
    manifest.provides = vec![ProvidedInterface {
        interface: "mesh.audio".to_string(),
        version: Some("1.0".to_string()),
        base_module: None,
        backend_name: Some(id.to_string()),
        priority: 100,
        optional_capabilities: Vec::new(),
    }];
    manifest
}

pub(super) fn module_instance(
    id: &str,
    entrypoint: Option<&str>,
) -> (tempfile::TempDir, ModuleInstance) {
    let dir = tempfile::tempdir().unwrap();
    if let Some(entrypoint) = entrypoint {
        let path = dir.path().join(entrypoint);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "function init()\nend\nfunction on_poll()\nend").unwrap();
    }
    let manifest = minimal_backend_manifest(id, entrypoint);
    let instance = ModuleInstance::new(
        manifest,
        dir.path().to_path_buf(),
        dir.path().join("module.json"),
        ManifestSource::CanonicalModuleJson,
    );
    (dir, instance)
}

pub(super) fn write_shell_discovery_manifest(module_dir: &Path, id: &str, payload_count: usize) {
    fs::create_dir_all(module_dir).unwrap();
    let mut optional_capabilities = String::new();
    for index in 0..payload_count {
        optional_capabilities.push_str(&format!(r#""service.demo.{index}""#));
        if index + 1 < payload_count {
            optional_capabilities.push(',');
        }
    }
    fs::write(
        module_dir.join("module.json"),
        format!(
            r#"{{
  "name": "{id}",
  "version": "0.1.0",
  "mesh": {{
    "apiVersion": "0.1",
    "kind": "ui",
    "entry": "src/main.mesh",
    "capabilities": {{
      "required": ["shell.surface"],
      "optional": [{optional_capabilities}]
    }}
  }}
}}"#
        ),
    )
    .unwrap();
}

/// A settings store with no stored overrides — backend candidates then carry
/// exactly the props their own manifests declare.
pub(super) fn test_settings() -> mesh_core_config::SettingsStore {
    mesh_core_config::SettingsStore::default()
}

pub(super) fn loaded_module(json: &str) -> LoadedModuleManifest {
    LoadedModuleManifest {
        manifest: ModuleManifest::from_json_str(json).unwrap().into(),
        path: PathBuf::from("<test>/module.json"),
        source: ModuleManifestSource::CanonicalModuleJson,
        diagnostics: Vec::new(),
        source_digest: None,
    }
}

pub(super) fn graph_from_json(root: &str, modules: Vec<&str>) -> InstalledModuleGraph {
    let root = format!(
        r#"{{
              "name": "@mesh/test-config",
              "version": "0.1.0",
              "mesh": {root}
            }}"#
    );
    InstalledModuleGraph::from_parts(
        RootModuleGraphManifest::from_json_str(&root).unwrap(),
        modules.into_iter().map(loaded_module).collect(),
    )
    .unwrap()
}

/// Points settings and the module graph at a test directory until dropped.
pub(super) struct IsolatedPaths {
    _settings: EnvGuard,
    _graph: EnvGuard,
}

// Fields drop in declaration order. Restore both paths before another test
// can acquire the lock and save them as its original environment.
pub(super) struct IsolatedSettings {
    _paths: IsolatedPaths,
    _lock: std::sync::MutexGuard<'static, ()>,
}

/// Isolate settings and profile writes from the repository configuration.
pub(super) fn isolated_settings_file(dir: &Path) -> IsolatedSettings {
    let lock = settings_env_lock();
    IsolatedSettings {
        _paths: isolated_settings_file_locked(dir, &lock),
        _lock: lock,
    }
}

/// [`isolated_settings_file`] for a test with several isolated directories.
/// Holding one [`settings_env_lock`] across them keeps each case from queueing
/// behind every other test that waits for the lock.
pub(super) fn isolated_settings_file_locked(
    dir: &Path,
    _lock: &std::sync::MutexGuard<'static, ()>,
) -> IsolatedPaths {
    let path = dir.join("settings.json");
    std::fs::write(&path, "{}").unwrap();
    IsolatedPaths {
        _settings: EnvGuard::set("MESH_SETTINGS_PATH", &path),
        _graph: isolated_module_graph(dir),
    }
}

/// Points the shell at an absent root graph under `dir`. Without it,
/// `Shell::new` reads the repository's `config/active-profile`, and settings
/// commits write into that real profile document.
pub(super) fn isolated_module_graph(dir: &Path) -> EnvGuard {
    EnvGuard::set("MESH_MODULE_GRAPH_PATH", &dir.join("module.json"))
}

pub(super) fn graph_with_theme_source(
    module_root: &Path,
    theme_id: &str,
    source_path: &str,
) -> InstalledModuleGraph {
    graph_with_theme_recommending(module_root, theme_id, source_path, "{}")
}

/// [`graph_with_theme_source`] whose theme declares `recommends` (a JSON
/// object with `fonts` and `icons` lists).
pub(super) fn graph_with_theme_recommending(
    module_root: &Path,
    theme_id: &str,
    source_path: &str,
    recommends: &str,
) -> InstalledModuleGraph {
    let module = format!(
        r#"{{
            "name": "@mesh/test-theme",
            "version": "0.1.0",
            "mesh": {{
                "apiVersion": "0.1",
                "kind": "theme",
                "provides": {{
                    "themes": [{{
                        "id": "{theme_id}",
                        "label": "Test theme",
                        "modes": {{ "default": "{source_path}" }},
                        "default_mode": "default",
                        "recommends": {recommends}
                    }}]
                }}
            }}
        }}"#
    );
    let manifest_path = module_root.join("module.json");
    let loaded = LoadedModuleManifest {
        manifest: ModuleManifest::from_json_str(&module).unwrap().into(),
        path: manifest_path,
        source: ModuleManifestSource::CanonicalModuleJson,
        diagnostics: Vec::new(),
        source_digest: None,
    };
    let root = r#"{
        "name": "@mesh/test-config",
        "version": "0.1.0",
        "mesh": {
            "schemaVersion": 1,
            "modulesDir": "modules",
            "modules": {
                "@mesh/test-theme": {
                    "kind": "theme",
                    "path": "@mesh/test-theme"
                }
            }
        }
    }"#;
    InstalledModuleGraph::from_parts(
        RootModuleGraphManifest::from_json_str(root).unwrap(),
        vec![loaded],
    )
    .unwrap()
}

pub(super) fn test_contract(interface: &str) -> InterfaceContract {
    InterfaceContract {
        interface: interface.to_string(),
        version: parse_contract_version("1.0").unwrap(),
        state_fields: vec![
            ContractStateField {
                name: "available".to_string(),
                field_type: "boolean".to_string(),
                description: None,
                ..Default::default()
            },
            ContractStateField {
                name: "percent".to_string(),
                field_type: "float".to_string(),
                description: None,
                ..Default::default()
            },
            ContractStateField {
                name: "muted".to_string(),
                field_type: "boolean".to_string(),
                description: None,
                ..Default::default()
            },
            ContractStateField {
                name: "source_module".to_string(),
                field_type: "string".to_string(),
                description: None,
                ..Default::default()
            },
        ],
        methods: vec![
            InterfaceMethod {
                name: "set_volume".to_string(),
                args: Vec::new(),
                returns: Some("Result".to_string()),
                coalesce: false.into(),
                state_binding: None,
            },
            InterfaceMethod {
                name: "set_muted".to_string(),
                args: vec![
                    InterfaceArgument {
                        name: "device_id".to_string(),
                        arg_type: "string".to_string(),
                    },
                    InterfaceArgument {
                        name: "muted".to_string(),
                        arg_type: "boolean".to_string(),
                    },
                ],
                returns: Some("Result".to_string()),
                coalesce: false.into(),
                state_binding: Some(mesh_core_service::StateBinding {
                    field: "muted".to_string(),
                    from_arg: Some("muted".to_string()),
                    toggle: false,
                }),
            },
        ],
        events: vec![InterfaceEvent {
            name: "VolumeChanged".to_string(),
            payload: vec![
                InterfaceArgument {
                    name: "device_id".to_string(),
                    arg_type: "string".to_string(),
                },
                InterfaceArgument {
                    name: "level".to_string(),
                    arg_type: "float".to_string(),
                },
            ],
        }],
        types: HashMap::new(),
        capabilities: ContractCapabilities::default(),
    }
}

pub(super) fn register_test_provider(
    interfaces: &impl TestInterfaceCatalogExt,
    interface: &str,
    provider_id: &str,
) {
    interfaces.register(InterfaceProvider {
        interface: interface.to_string(),
        version: Some("1.0".to_string()),
        base_module: Some("@mesh/test-interface".to_string()),
        provider_module: provider_id.to_string(),
        backend_name: provider_id.to_string(),
        priority: 100,
    });
}

pub(super) fn backend_runtime_slot(
    runtime: &Runtime,
    interface: &str,
    provider_id: &str,
) -> (BackendRuntimeSlot, mpsc::Receiver<ServiceCommandMsg>) {
    let (command_tx, command_rx) = mpsc::channel(mesh_core_backend::BACKEND_COMMAND_QUEUE_CAPACITY);
    let task = runtime.spawn(async {
        std::future::pending::<()>().await;
    });
    (
        BackendRuntimeSlot {
            interface: interface.to_string(),
            provider_id: provider_id.to_string(),
            event_provider_id: Arc::new(std::sync::RwLock::new(provider_id.to_string())),
            identity: Arc::new(std::sync::RwLock::new(BackendIdentity::default())),
            generation: 0,
            command_tx,
            settings_tx: tokio::sync::watch::channel(serde_json::json!({})).0,
            task: task.abort_handle(),
            tasks: None,
            observer: None,
        },
        command_rx,
    )
}

pub(super) fn graph_with_theme_modes(
    module_root: &Path,
    theme_id: &str,
    modes: impl IntoIterator<Item = (&'static str, &'static str, &'static str, &'static str)>,
    default_mode: &str,
) -> InstalledModuleGraph {
    let mut mode_paths = serde_json::Map::new();
    let mut mode_metadata = serde_json::Map::new();
    for (name, path, color_scheme, contrast) in modes {
        mode_paths.insert(name.to_string(), serde_json::json!(path));
        mode_metadata.insert(
            name.to_string(),
            serde_json::json!({
                "color_scheme": color_scheme,
                "contrast": contrast,
            }),
        );
    }
    let module = serde_json::json!({
        "name": "@mesh/test-theme",
        "version": "0.1.0",
        "mesh": {
            "apiVersion": "0.1",
            "kind": "theme",
            "contributes": {
                "themes": [{
                    "id": theme_id,
                    "label": "Test theme",
                    "modes": mode_paths,
                    "default_mode": default_mode,
                    "mode_metadata": mode_metadata
                }]
            }
        }
    })
    .to_string();
    let loaded = LoadedModuleManifest {
        manifest: ModuleManifest::from_json_str(&module).unwrap().into(),
        path: module_root.join("module.json"),
        source: ModuleManifestSource::CanonicalModuleJson,
        diagnostics: Vec::new(),
        source_digest: None,
    };
    let root = r#"{
        "name": "@mesh/test-config",
        "version": "0.1.0",
        "mesh": {
            "schemaVersion": 1,
            "modulesDir": "modules",
            "modules": {
                "@mesh/test-theme": {
                    "kind": "theme",
                    "path": "@mesh/test-theme"
                }
            }
        }
    }"#;
    InstalledModuleGraph::from_parts(
        RootModuleGraphManifest::from_json_str(root).unwrap(),
        vec![loaded],
    )
    .unwrap()
}

pub(super) fn service_update(
    interface: &str,
    provider_id: &str,
    payload: serde_json::Value,
) -> ServiceEvent {
    ServiceEvent::Updated {
        service: interface.to_string(),
        source_module: provider_id.to_string(),
        payload,
    }
}

/// Count the recorded `Updated` events for one interface.
///
/// A reload broadcasts every service whose state it touched — a theme reload
/// also publishes `mesh.settings` — so asserting on the total makes a test
/// about one service fail when an unrelated service starts broadcasting.
pub(super) fn recorded_updates_for(
    events: &Arc<Mutex<Vec<ServiceEvent>>>,
    interface: &str,
) -> usize {
    events
        .lock()
        .unwrap()
        .iter()
        .filter(
            |event| matches!(event, ServiceEvent::Updated { service, .. } if service == interface),
        )
        .count()
}

pub(super) struct RecordingComponent {
    pub(super) events: Arc<Mutex<Vec<ServiceEvent>>>,
    pub(super) keybinds: Vec<mesh_core_debug::DebugKeybindEntry>,
    pub(super) unmount_effects: Vec<CoreRequest>,
}

impl RecordingComponent {
    pub(super) fn new(events: Arc<Mutex<Vec<ServiceEvent>>>) -> Self {
        Self {
            events,
            keybinds: Vec::new(),
            unmount_effects: Vec::new(),
        }
    }

    pub(super) fn with_keybinds(
        events: Arc<Mutex<Vec<ServiceEvent>>>,
        keybinds: Vec<mesh_core_debug::DebugKeybindEntry>,
    ) -> Self {
        Self {
            events,
            keybinds,
            unmount_effects: Vec::new(),
        }
    }
}

impl super::types::ShellComponent for RecordingComponent {
    fn id(&self) -> &str {
        "@test/recording"
    }

    fn surface_id(&self) -> &str {
        "@test/recording"
    }

    fn mount(
        &mut self,
        _ctx: super::types::ComponentContext,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn unmount(&mut self) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(std::mem::take(&mut self.unmount_effects))
    }

    fn handle_core_event(
        &mut self,
        _event: &super::types::CoreEvent,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn handle_service_event(
        &mut self,
        event: &ServiceEvent,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        self.events.lock().unwrap().push(event.clone());
        Ok(Vec::new())
    }

    fn tick(&mut self) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn wants_render(&self) -> bool {
        false
    }

    fn render(
        &mut self,
        _surface: &mut dyn mesh_core_wayland::ShellSurface,
    ) -> Result<(), super::types::ComponentError> {
        Ok(())
    }

    fn paint(
        &mut self,
        _theme: &mesh_core_theme::Theme,
        _extent: crate::shell::types::SurfaceExtent,
        _canvas: &mut mesh_core_render::SurfaceCanvas,
        _scale: f32,
    ) -> Result<(), super::types::ComponentError> {
        Ok(())
    }

    fn theme_changed(&mut self) -> Result<(), super::types::ComponentError> {
        Ok(())
    }

    fn debug_keybinds(&self) -> Vec<mesh_core_debug::DebugKeybindEntry> {
        self.keybinds.clone()
    }
}

#[derive(Default)]
pub(super) struct IndexedRecordingState {
    pub(super) observed: usize,
    pub(super) handled: Vec<ServiceEvent>,
    pub(super) cached: Vec<ServiceEvent>,
    pub(super) settled_offscreen: usize,
    /// When true, `handle_service_event`/`handle_service_event_with_generation`
    /// return `ComponentError::Failed` instead of recording the event, so a
    /// test can simulate one broken component's service-event handler
    /// without touching every other `IndexedRecordingComponent` in the same
    /// delivery pass.
    pub(super) fail_handling: bool,
}

pub(super) struct IndexedRecordingComponent {
    pub(super) id: String,
    pub(super) summary: Arc<Mutex<Option<ServiceObservationSummary>>>,
    pub(super) state: Arc<Mutex<IndexedRecordingState>>,
}

impl IndexedRecordingComponent {
    pub(super) fn new(
        id: &str,
        summary: Arc<Mutex<Option<ServiceObservationSummary>>>,
        state: Arc<Mutex<IndexedRecordingState>>,
    ) -> Self {
        Self {
            id: id.to_string(),
            summary,
            state,
        }
    }
}

impl super::types::ShellComponent for IndexedRecordingComponent {
    fn id(&self) -> &str {
        &self.id
    }

    fn surface_id(&self) -> &str {
        &self.id
    }

    fn mount(
        &mut self,
        _ctx: super::types::ComponentContext,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn handle_core_event(
        &mut self,
        _event: &super::types::CoreEvent,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn handle_service_event(
        &mut self,
        event: &ServiceEvent,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        if self.state.lock().unwrap().fail_handling {
            return Err(super::types::ComponentError::Failed {
                component_id: self.id.clone(),
                message: "injected test failure".to_string(),
            });
        }
        self.state.lock().unwrap().handled.push(event.clone());
        Ok(Vec::new())
    }

    fn cache_service_payload(&mut self, event: &ServiceEvent) {
        self.state.lock().unwrap().cached.push(event.clone());
    }

    fn reload_source(&mut self) -> Result<bool, super::types::ComponentError> {
        Ok(true)
    }

    fn settle_effects_offscreen(
        &mut self,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        self.state.lock().unwrap().settled_offscreen += 1;
        Ok(Vec::new())
    }

    fn observes_service_event(&self, _event: &ServiceEvent) -> bool {
        self.state.lock().unwrap().observed += 1;
        let Some(summary) = self.summary.lock().unwrap().clone() else {
            return true;
        };
        indexed_summary_observes_event(&summary, _event)
    }

    fn service_observation_summary(&self) -> Option<ServiceObservationSummary> {
        self.summary.lock().unwrap().clone()
    }

    fn tick(&mut self) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn wants_render(&self) -> bool {
        false
    }

    fn render(
        &mut self,
        _surface: &mut dyn mesh_core_wayland::ShellSurface,
    ) -> Result<(), super::types::ComponentError> {
        Ok(())
    }

    fn paint(
        &mut self,
        _theme: &mesh_core_theme::Theme,
        _extent: crate::shell::types::SurfaceExtent,
        _canvas: &mut mesh_core_render::SurfaceCanvas,
        _scale: f32,
    ) -> Result<(), super::types::ComponentError> {
        Ok(())
    }

    fn theme_changed(&mut self) -> Result<(), super::types::ComponentError> {
        Ok(())
    }
}

pub(super) fn indexed_summary_observes_event(
    summary: &ServiceObservationSummary,
    event: &ServiceEvent,
) -> bool {
    match event {
        ServiceEvent::Updated { service, .. } => {
            let service_name = service_name_from_interface(service);
            summary
                .update_services
                .iter()
                .any(|observed| observed == &service_name)
        }
        ServiceEvent::InterfaceEvent { service, name, .. } => {
            let service_name = service_name_from_interface(service);
            summary
                .interface_events
                .iter()
                .any(|observed| observed.service == service_name && observed.event == *name)
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct FocusRecordingState {
    pub(super) releases: usize,
    pub(super) registered_popovers: Vec<(String, String)>,
    pub(super) received_focus: Vec<(TabFocusTarget, Option<(String, String)>, bool)>,
    pub(super) keyboard_mode_overrides: Vec<Option<mesh_core_wayland::KeyboardMode>>,
    pub(super) window_states: Vec<mesh_core_wayland::WindowStates>,
    /// Every role this surface was told it had been realized under, in order.
    pub(super) applied_roles: Vec<mesh_core_wayland::SurfaceRole>,
    /// Primary presses the shell reported on other components' surfaces.
    pub(super) presses_elsewhere: usize,
    pub(super) awaits_outside_interaction: bool,
    pub(super) outside_interactions: Vec<bool>,
}

pub(super) struct FocusRecordingComponent {
    pub(super) module_id: String,
    pub(super) surface_id: String,
    pub(super) state: Arc<Mutex<FocusRecordingState>>,
    pub(super) popover_margin_left: i32,
    pub(super) role: mesh_core_wayland::SurfaceRole,
    pub(super) promotable: bool,
    pub(super) settings_role_change: Option<mesh_core_wayland::SurfaceRole>,
    pub(super) pending_settings_role_change: Option<mesh_core_wayland::SurfaceRole>,
    pub(super) always_render: bool,
}

impl FocusRecordingComponent {
    pub(super) fn new(surface_id: &str, state: Arc<Mutex<FocusRecordingState>>) -> Self {
        Self {
            module_id: surface_id.to_string(),
            surface_id: surface_id.to_string(),
            state,
            popover_margin_left: 0,
            role: mesh_core_wayland::SurfaceRole::Layer,
            promotable: false,
            settings_role_change: None,
            pending_settings_role_change: None,
            always_render: false,
        }
    }

    /// A surface that declared `mesh.surface.promotable`, i.e. one the shell
    /// will move between chrome and a window at runtime.
    pub(super) fn promotable(surface_id: &str, state: Arc<Mutex<FocusRecordingState>>) -> Self {
        Self {
            promotable: true,
            ..Self::new(surface_id, state)
        }
    }

    pub(super) fn with_popover_margin_left(
        surface_id: &str,
        state: Arc<Mutex<FocusRecordingState>>,
        popover_margin_left: i32,
    ) -> Self {
        Self {
            popover_margin_left,
            ..Self::new(surface_id, state)
        }
    }

    pub(super) fn rendering_window(
        surface_id: &str,
        state: Arc<Mutex<FocusRecordingState>>,
    ) -> Self {
        Self {
            role: mesh_core_wayland::SurfaceRole::Window,
            always_render: true,
            ..Self::new(surface_id, state)
        }
    }

    pub(super) fn with_settings_role_change(
        mut self,
        role: mesh_core_wayland::SurfaceRole,
    ) -> Self {
        self.settings_role_change = Some(role);
        self
    }
}

impl super::types::ShellComponent for FocusRecordingComponent {
    fn surface_window_states_changed(&mut self, states: mesh_core_wayland::WindowStates) -> bool {
        let mut state = self.state.lock().unwrap();
        if state.window_states.last() == Some(&states) {
            return false;
        }
        state.window_states.push(states);
        true
    }

    fn id(&self) -> &str {
        &self.module_id
    }

    fn surface_id(&self) -> &str {
        &self.surface_id
    }

    fn initial_visibility(&self) -> Option<bool> {
        Some(true)
    }

    fn mount(
        &mut self,
        _ctx: super::types::ComponentContext,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn handle_core_event(
        &mut self,
        _event: &super::types::CoreEvent,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn handle_service_event(
        &mut self,
        _event: &ServiceEvent,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn tick(&mut self) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn wants_render(&self) -> bool {
        self.always_render
    }

    fn render(
        &mut self,
        _surface: &mut dyn mesh_core_wayland::ShellSurface,
    ) -> Result<(), super::types::ComponentError> {
        Ok(())
    }

    fn paint(
        &mut self,
        _theme: &mesh_core_theme::Theme,
        _extent: crate::shell::types::SurfaceExtent,
        _canvas: &mut mesh_core_render::SurfaceCanvas,
        _scale: f32,
    ) -> Result<(), super::types::ComponentError> {
        Ok(())
    }

    fn theme_changed(&mut self) -> Result<(), super::types::ComponentError> {
        Ok(())
    }

    fn receive_focus_transfer(
        &mut self,
        target: &TabFocusTarget,
        return_focus: Option<(String, String)>,
        close_on_focus_leave: bool,
    ) {
        self.state.lock().unwrap().received_focus.push((
            target.clone(),
            return_focus,
            close_on_focus_leave,
        ));
    }

    fn release_focus_for_transfer(&mut self) {
        self.state.lock().unwrap().releases += 1;
    }

    fn pointer_pressed_on_other_surface(
        &mut self,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        self.state.lock().unwrap().presses_elsewhere += 1;
        Ok(Vec::new())
    }

    fn awaits_outside_interaction(&self) -> bool {
        self.state.lock().unwrap().awaits_outside_interaction
    }

    fn interacted_outside_shell(
        &mut self,
        focus_left: bool,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        self.state.lock().unwrap().outside_interactions.push(focus_left);
        Ok(Vec::new())
    }

    fn register_popover_trigger(&mut self, trigger_key: String, popover_surface: String) {
        self.state
            .lock()
            .unwrap()
            .registered_popovers
            .push((trigger_key, popover_surface));
    }

    fn set_keyboard_mode_override(&mut self, mode: Option<mesh_core_wayland::KeyboardMode>) {
        self.state
            .lock()
            .unwrap()
            .keyboard_mode_overrides
            .push(mode);
    }

    fn popover_margin_left(&self) -> i32 {
        self.popover_margin_left
    }

    fn surface_role(&self) -> mesh_core_wayland::SurfaceRole {
        self.role
    }

    fn surface_promotable(&self) -> bool {
        self.promotable
    }

    fn apply_settings(
        &mut self,
        _settings: &Arc<mesh_core_config::SettingsStore>,
    ) -> Result<bool, super::types::ComponentError> {
        self.pending_settings_role_change = self.settings_role_change;
        Ok(self.settings_role_change.is_some())
    }

    fn pending_surface_role_change(&self) -> Option<mesh_core_wayland::SurfaceRole> {
        self.pending_settings_role_change
    }

    fn surface_role_changed(&mut self, role: mesh_core_wayland::SurfaceRole) -> bool {
        self.role = role;
        self.pending_settings_role_change = None;
        self.state.lock().unwrap().applied_roles.push(role);
        true
    }
}

#[derive(Debug, Clone)]
pub(super) struct PopoverHarnessState {
    pub(super) open: bool,
    pub(super) node_key: String,
    pub(super) kind: super::types::ChildSurfaceKind,
    pub(super) anchor_rect: (i32, i32, i32, i32),
    pub(super) content_size: (u32, u32),
    /// Reserve around the popover content for descendant shadow/filter
    /// overshoot: (left, top, right, bottom).
    pub(super) content_padding: (u32, u32, u32, u32),
    pub(super) placement: mesh_core_elements::PopoverPlacement,
    pub(super) popover_trigger: Option<super::types::PopoverTriggerReference>,
    pub(super) painted_nodes: Vec<String>,
    /// Font aliases in effect during each child paint.
    pub(super) child_text_revisions: Vec<mesh_core_elements::TextMeasureRevisions>,
    pub(super) animation_child_only: bool,
    /// The component has no dirty state of its own.
    pub(super) clean: bool,
    pub(super) render_calls: usize,
    pub(super) surface_exits: Vec<bool>,
    pub(super) exiting_paints: Vec<bool>,
    /// The closing child keys the shell last handed the component.
    pub(super) closing_keys: Vec<String>,
    pub(super) child_inputs: Vec<(String, ComponentInput)>,
    pub(super) surface_sizes: Vec<(u32, u32)>,
    pub(super) profiling_enabled: Vec<bool>,
    pub(super) hide_transition_ms: u64,
    pub(super) paint_generation: Option<u64>,
    pub(super) present_damage: Option<Vec<mesh_core_render::DamageRect>>,
    /// A second open popover, nested in the first, with the same placement.
    pub(super) nested_node_key: Option<String>,
    /// Popover nodes that are no longer in the tree: they paint nothing.
    pub(super) missing_nodes: Vec<String>,
    pub(super) surface_size: (u32, u32),
}

impl Default for PopoverHarnessState {
    fn default() -> Self {
        Self {
            open: true,
            node_key: "root/popover".into(),
            kind: super::types::ChildSurfaceKind::Popover,
            anchor_rect: (8, 10, 40, 16),
            content_size: (72, 32),
            content_padding: (0, 0, 0, 0),
            placement: mesh_core_elements::PopoverPlacement::default(),
            popover_trigger: None,
            painted_nodes: Vec::new(),
            child_text_revisions: Vec::new(),
            animation_child_only: false,
            clean: false,
            render_calls: 0,
            surface_exits: Vec::new(),
            exiting_paints: Vec::new(),
            closing_keys: Vec::new(),
            child_inputs: Vec::new(),
            surface_sizes: Vec::new(),
            profiling_enabled: Vec::new(),
            hide_transition_ms: 0,
            paint_generation: None,
            present_damage: None,
            nested_node_key: None,
            missing_nodes: Vec::new(),
            surface_size: (120, 36),
        }
    }
}

pub(super) struct PopoverHarnessComponent {
    pub(super) surface_id: String,
    pub(super) state: Arc<Mutex<PopoverHarnessState>>,
}

impl PopoverHarnessComponent {
    pub(super) fn new(state: Arc<Mutex<PopoverHarnessState>>) -> Self {
        Self {
            surface_id: "@test/popover-host".into(),
            state,
        }
    }
}

impl super::types::ShellComponent for PopoverHarnessComponent {
    fn set_surface_exiting(&mut self, exiting: bool) {
        self.state.lock().unwrap().surface_exits.push(exiting);
    }

    fn id(&self) -> &str {
        &self.surface_id
    }

    fn surface_id(&self) -> &str {
        &self.surface_id
    }

    fn initial_visibility(&self) -> Option<bool> {
        Some(true)
    }

    fn mount(
        &mut self,
        _ctx: super::types::ComponentContext,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn handle_core_event(
        &mut self,
        _event: &super::types::CoreEvent,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn handle_service_event(
        &mut self,
        _event: &ServiceEvent,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn tick(&mut self) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn wants_render(&self) -> bool {
        !self.state.lock().unwrap().clean
    }

    fn animation_child_render_targets(&self, _: &[&str]) -> Option<Vec<String>> {
        let state = self.state.lock().unwrap();
        state
            .animation_child_only
            .then(|| vec![state.node_key.clone()])
    }

    fn wants_immediate_rerender(&self) -> bool {
        false
    }

    fn render(
        &mut self,
        surface: &mut dyn mesh_core_wayland::ShellSurface,
    ) -> Result<(), super::types::ComponentError> {
        let mut state = self.state.lock().unwrap();
        state.render_calls += 1;
        let (width, height) = state.surface_size;
        surface.set_size(width, height);
        Ok(())
    }

    fn paint(
        &mut self,
        _theme: &mesh_core_theme::Theme,
        _extent: crate::shell::types::SurfaceExtent,
        buffer: &mut mesh_core_render::SurfaceCanvas,
        _scale: f32,
    ) -> Result<(), super::types::ComponentError> {
        buffer
            .as_raster_mut()
            .expect("test canvases are CPU buffers")
            .clear(mesh_core_elements::style::Color {
                r: 8,
                g: 8,
                b: 8,
                a: 255,
            });
        Ok(())
    }

    fn theme_changed(&mut self) -> Result<(), super::types::ComponentError> {
        Ok(())
    }

    fn set_closing_child_keys_from_slice(&mut self, keys: &[&str]) {
        self.state.lock().unwrap().closing_keys =
            keys.iter().map(|key| (*key).to_owned()).collect();
    }

    fn child_surface_requests(&self) -> Vec<super::types::ChildSurfaceRequest> {
        let state = self.state.lock().unwrap();
        if !state.open {
            return Vec::new();
        }
        std::iter::once(&state.node_key)
            .chain(state.nested_node_key.as_ref())
            .map(|node_key| super::types::ChildSurfaceRequest {
                node_key: node_key.clone(),
                kind: state.kind,
                anchor_rect: state.anchor_rect,
                content_size: state.content_size,
                content_padding: state.content_padding,
                placement: state.placement,
                popover_trigger: state.popover_trigger.clone(),
            })
            .collect()
    }

    fn set_child_surface_promoted(&mut self, node_key: &str, promoted: bool) -> bool {
        let mut state = self.state.lock().unwrap();
        if state.node_key != node_key {
            return false;
        }
        let kind = if promoted {
            super::types::ChildSurfaceKind::Window
        } else {
            super::types::ChildSurfaceKind::Popover
        };
        if state.kind == kind {
            return false;
        }
        state.kind = kind;
        true
    }

    fn paint_child_surface(
        &self,
        node_key: &str,
        buffer: &mut mesh_core_render::SurfaceCanvas,
        _scale: f32,
        _content_offset: (u32, u32),
        exiting: bool,
    ) -> Result<bool, super::types::ComponentError> {
        let mut state = self.state.lock().unwrap();
        if state.missing_nodes.iter().any(|missing| missing == node_key) {
            return Ok(false);
        }
        state.painted_nodes.push(node_key.to_string());
        state.exiting_paints.push(exiting);
        state
            .child_text_revisions
            .push(mesh_core_elements::TextMeasurer::revisions(
                &mesh_core_render::SharedTextMeasurer,
            ));
        buffer
            .as_raster_mut()
            .expect("test canvases are CPU buffers")
            .clear(mesh_core_elements::style::Color {
                r: 24,
                g: 48,
                b: 96,
                a: 255,
            });
        Ok(true)
    }

    fn child_surface_paint_generation(&self, _node_key: &str) -> Option<u64> {
        self.state.lock().unwrap().paint_generation
    }

    fn child_surface_present_damage(
        &self,
        _node_key: &str,
    ) -> Option<Vec<mesh_core_render::DamageRect>> {
        self.state.lock().unwrap().present_damage.clone()
    }

    fn child_hide_transition_ms(&self, _node_key: &str) -> u64 {
        self.state.lock().unwrap().hide_transition_ms
    }

    fn handle_child_surface_input(
        &mut self,
        node_key: &str,
        _theme: &mesh_core_theme::Theme,
        _width: u32,
        _height: u32,
        _content_offset: (f32, f32),
        input: ComponentInput,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        self.state
            .lock()
            .unwrap()
            .child_inputs
            .push((node_key.to_string(), input));
        Ok(Vec::new())
    }

    fn surface_size_changed(&mut self, width: u32, height: u32) -> bool {
        self.state
            .lock()
            .unwrap()
            .surface_sizes
            .push((width, height));
        true
    }

    fn set_profiling_enabled(&mut self, enabled: bool) {
        self.state.lock().unwrap().profiling_enabled.push(enabled);
    }
}

pub(super) struct RecordingClipboard {
    pub(super) writes: Arc<Mutex<Vec<String>>>,
}

#[derive(Debug, Default)]
pub(super) struct TransitionRecordingState {
    pub(super) unmaps: Vec<bool>,
    pub(super) exiting: Vec<bool>,
    pub(super) exit_settled: bool,
}

pub(super) struct TransitionRecordingComponent {
    pub(super) module_id: String,
    pub(super) surface_id: String,
    pub(super) hide_transition_ms: u64,
    pub(super) state: Arc<Mutex<TransitionRecordingState>>,
}

impl TransitionRecordingComponent {
    pub(super) fn new(
        surface_id: &str,
        hide_transition_ms: u64,
        state: Arc<Mutex<TransitionRecordingState>>,
    ) -> Self {
        Self {
            module_id: surface_id.to_string(),
            surface_id: surface_id.to_string(),
            hide_transition_ms,
            state,
        }
    }

    /// A profile root instance: the surface is named by instance, not module.
    pub(super) fn instance(
        module_id: &str,
        surface_id: &str,
        state: Arc<Mutex<TransitionRecordingState>>,
    ) -> Self {
        Self {
            module_id: module_id.to_string(),
            ..Self::new(surface_id, 0, state)
        }
    }
}

impl super::types::ShellComponent for TransitionRecordingComponent {
    fn id(&self) -> &str {
        &self.module_id
    }

    fn surface_id(&self) -> &str {
        &self.surface_id
    }

    fn initial_visibility(&self) -> Option<bool> {
        Some(true)
    }

    fn mount(
        &mut self,
        _ctx: super::types::ComponentContext,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn handle_core_event(
        &mut self,
        _event: &super::types::CoreEvent,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn handle_service_event(
        &mut self,
        _event: &ServiceEvent,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn tick(&mut self) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn wants_render(&self) -> bool {
        false
    }

    fn render(
        &mut self,
        _surface: &mut dyn mesh_core_wayland::ShellSurface,
    ) -> Result<(), super::types::ComponentError> {
        Ok(())
    }

    fn paint(
        &mut self,
        _theme: &mesh_core_theme::Theme,
        _extent: crate::shell::types::SurfaceExtent,
        _canvas: &mut mesh_core_render::SurfaceCanvas,
        _scale: f32,
    ) -> Result<(), super::types::ComponentError> {
        Ok(())
    }

    fn theme_changed(&mut self) -> Result<(), super::types::ComponentError> {
        Ok(())
    }

    fn hide_transition_ms(&self) -> u64 {
        self.hide_transition_ms
    }

    fn set_surface_exiting(&mut self, exiting: bool) {
        self.state.lock().unwrap().exiting.push(exiting);
    }

    fn surface_unmapped(
        &mut self,
        interrupted: bool,
    ) -> Result<Vec<CoreRequest>, super::types::ComponentError> {
        self.state.lock().unwrap().unmaps.push(interrupted);
        Ok(Vec::new())
    }

    fn exit_settled(&self) -> bool {
        self.state.lock().unwrap().exit_settled
    }
}

#[derive(Default)]
pub(super) struct InputSizeRecordingState {
    pub(super) sizes: Vec<(u32, u32)>,
    pub(super) leaves: usize,
}

pub(super) struct InputSizeRecordingComponent {
    pub(super) state: Arc<Mutex<InputSizeRecordingState>>,
    pub(super) content_size: (u32, u32),
}

impl InputSizeRecordingComponent {
    pub(super) fn new(
        state: Arc<Mutex<InputSizeRecordingState>>,
        content_size: (u32, u32),
    ) -> Self {
        Self {
            state,
            content_size,
        }
    }
}

impl super::types::ShellComponent for InputSizeRecordingComponent {
    fn id(&self) -> &str {
        "@test/input-size"
    }

    fn surface_id(&self) -> &str {
        "@test/input-size"
    }

    fn initial_visibility(&self) -> Option<bool> {
        Some(true)
    }

    fn mount(
        &mut self,
        _ctx: super::types::ComponentContext,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn handle_core_event(
        &mut self,
        _event: &super::types::CoreEvent,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn handle_service_event(
        &mut self,
        _event: &ServiceEvent,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn tick(&mut self) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn wants_render(&self) -> bool {
        false
    }

    fn render(
        &mut self,
        _surface: &mut dyn mesh_core_wayland::ShellSurface,
    ) -> Result<(), super::types::ComponentError> {
        Ok(())
    }

    fn paint(
        &mut self,
        _theme: &mesh_core_theme::Theme,
        _extent: crate::shell::types::SurfaceExtent,
        _canvas: &mut mesh_core_render::SurfaceCanvas,
        _scale: f32,
    ) -> Result<(), super::types::ComponentError> {
        Ok(())
    }

    fn theme_changed(&mut self) -> Result<(), super::types::ComponentError> {
        Ok(())
    }

    fn handle_input(
        &mut self,
        _theme: &mesh_core_theme::Theme,
        width: u32,
        height: u32,
        input: ComponentInput,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        let mut state = self.state.lock().unwrap();
        if matches!(input, ComponentInput::PointerLeave) {
            state.leaves += 1;
        } else {
            state.sizes.push((width, height));
        }
        Ok(Vec::new())
    }

    fn content_input_size(&self) -> Option<(u32, u32)> {
        Some(self.content_size)
    }
}

pub(super) struct PopupGeometryRecordingComponent {
    pub(super) surface_id: String,
    pub(super) declared_size: (u32, u32),
    pub(super) stale_surface_size: (u32, u32),
}

impl PopupGeometryRecordingComponent {
    pub(super) fn new(
        surface_id: &str,
        declared_size: (u32, u32),
        stale_surface_size: (u32, u32),
    ) -> Self {
        Self {
            surface_id: surface_id.to_string(),
            declared_size,
            stale_surface_size,
        }
    }
}

impl super::types::ShellComponent for PopupGeometryRecordingComponent {
    fn id(&self) -> &str {
        &self.surface_id
    }

    fn surface_id(&self) -> &str {
        &self.surface_id
    }

    fn initial_visibility(&self) -> Option<bool> {
        Some(false)
    }

    fn mount(
        &mut self,
        _ctx: super::types::ComponentContext,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn handle_core_event(
        &mut self,
        _event: &super::types::CoreEvent,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn handle_service_event(
        &mut self,
        _event: &ServiceEvent,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn tick(&mut self) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn wants_render(&self) -> bool {
        true
    }

    fn render(
        &mut self,
        surface: &mut dyn mesh_core_wayland::ShellSurface,
    ) -> Result<(), super::types::ComponentError> {
        surface.set_size(self.stale_surface_size.0, self.stale_surface_size.1);
        Ok(())
    }

    fn paint(
        &mut self,
        _theme: &mesh_core_theme::Theme,
        _extent: crate::shell::types::SurfaceExtent,
        _canvas: &mut mesh_core_render::SurfaceCanvas,
        _scale: f32,
    ) -> Result<(), super::types::ComponentError> {
        Ok(())
    }

    fn theme_changed(&mut self) -> Result<(), super::types::ComponentError> {
        Ok(())
    }

    fn declared_or_measured_size(&self) -> (u32, u32) {
        self.declared_size
    }

    fn needs_content_measure(&self) -> bool {
        self.declared_size == (0, 0)
    }
}

/// A floating (right-anchored, no exclusive zone) layer component that models
/// the real surface-config lifecycle rather than a simplified one:
///
/// - `render` writes the surface record only while the config is dirty, which is
///   what keeps a quiet component from re-deriving its placement every frame;
/// - a size change drops the cached measurement, so the next `render` has
///   nothing to report and writes `(0, 0)`;
/// - a paint restores the measurement but does *not* re-dirty the config when
///   the content measures exactly what it was laid out against.
///
/// Together those three make the shell's second render pass recompute a
/// configure from the first pass's unmeasured dimensions unless it re-dirties
/// the config itself — and on a floating layer surface `(0, 0)` is not "unknown"
/// but "span the output", which the protocol layer has to clamp.
pub(super) struct SurfaceConfigLifecycleComponent {
    pub(super) surface_id: String,
    pub(super) content_size: (u32, u32),
    pub(super) measured: Option<(u32, u32)>,
    pub(super) surface_config_dirty: bool,
}

impl SurfaceConfigLifecycleComponent {
    pub(super) fn new(surface_id: &str, content_size: (u32, u32)) -> Self {
        Self {
            surface_id: surface_id.to_string(),
            content_size,
            measured: None,
            surface_config_dirty: true,
        }
    }
}

impl super::types::ShellComponent for SurfaceConfigLifecycleComponent {
    fn id(&self) -> &str {
        &self.surface_id
    }

    fn surface_id(&self) -> &str {
        &self.surface_id
    }

    fn initial_visibility(&self) -> Option<bool> {
        Some(false)
    }

    fn mount(
        &mut self,
        _ctx: super::types::ComponentContext,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn handle_core_event(
        &mut self,
        _event: &super::types::CoreEvent,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn handle_service_event(
        &mut self,
        _event: &ServiceEvent,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn tick(&mut self) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn wants_render(&self) -> bool {
        true
    }

    fn render(
        &mut self,
        surface: &mut dyn mesh_core_wayland::ShellSurface,
    ) -> Result<(), super::types::ComponentError> {
        if !self.surface_config_dirty {
            return Ok(());
        }
        self.surface_config_dirty = false;
        surface.anchor(mesh_core_wayland::Edge::Right);
        surface.set_exclusive_zone(0);
        let (width, height) = self.measured.unwrap_or((0, 0));
        surface.set_size(width, height);
        Ok(())
    }

    fn paint(
        &mut self,
        _theme: &mesh_core_theme::Theme,
        _extent: crate::shell::types::SurfaceExtent,
        _canvas: &mut mesh_core_render::SurfaceCanvas,
        _scale: f32,
    ) -> Result<(), super::types::ComponentError> {
        self.measured = Some(self.content_size);
        Ok(())
    }

    fn theme_changed(&mut self) -> Result<(), super::types::ComponentError> {
        Ok(())
    }

    fn surface_size_changed(&mut self, _width: u32, _height: u32) -> bool {
        self.measured = None;
        self.surface_config_dirty = true;
        true
    }

    fn invalidate_surface_config(&mut self) {
        self.surface_config_dirty = true;
    }

    fn declared_or_measured_size(&self) -> (u32, u32) {
        self.measured.unwrap_or((0, 0))
    }

    fn needs_content_measure(&self) -> bool {
        self.measured.is_none()
    }
}

pub(super) struct MeasuredLayerGeometryComponent {
    pub(super) surface_id: String,
    pub(super) declared_size: (u32, u32),
    pub(super) current_size: (u32, u32),
}

impl MeasuredLayerGeometryComponent {
    pub(super) fn new(
        surface_id: &str,
        declared_size: (u32, u32),
        initial_size: (u32, u32),
    ) -> Self {
        Self {
            surface_id: surface_id.to_string(),
            declared_size,
            current_size: initial_size,
        }
    }
}

impl super::types::ShellComponent for MeasuredLayerGeometryComponent {
    fn id(&self) -> &str {
        &self.surface_id
    }

    fn surface_id(&self) -> &str {
        &self.surface_id
    }

    fn initial_visibility(&self) -> Option<bool> {
        Some(false)
    }

    fn mount(
        &mut self,
        _ctx: super::types::ComponentContext,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn handle_core_event(
        &mut self,
        _event: &super::types::CoreEvent,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn handle_service_event(
        &mut self,
        _event: &ServiceEvent,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn tick(&mut self) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn wants_render(&self) -> bool {
        true
    }

    fn render(
        &mut self,
        surface: &mut dyn mesh_core_wayland::ShellSurface,
    ) -> Result<(), super::types::ComponentError> {
        surface.set_size(self.current_size.0, self.current_size.1);
        Ok(())
    }

    fn paint(
        &mut self,
        _theme: &mesh_core_theme::Theme,
        _extent: crate::shell::types::SurfaceExtent,
        _canvas: &mut mesh_core_render::SurfaceCanvas,
        _scale: f32,
    ) -> Result<(), super::types::ComponentError> {
        self.current_size = self.declared_size;
        Ok(())
    }

    fn theme_changed(&mut self) -> Result<(), super::types::ComponentError> {
        Ok(())
    }

    fn declared_or_measured_size(&self) -> (u32, u32) {
        self.current_size
    }
}

impl ClipboardWriter for RecordingClipboard {
    fn write_text(&mut self, text: &str) -> Result<(), ClipboardError> {
        self.writes.lock().unwrap().push(text.to_string());
        Ok(())
    }
}

pub(super) struct DeadlineTickComponent {
    pub(super) surface_id: String,
    pub(super) deadline: Option<Instant>,
}

impl DeadlineTickComponent {
    pub(super) fn new(surface_id: &str, deadline: Option<Instant>) -> Self {
        Self {
            surface_id: surface_id.to_string(),
            deadline,
        }
    }
}

impl super::types::ShellComponent for DeadlineTickComponent {
    fn id(&self) -> &str {
        &self.surface_id
    }

    fn surface_id(&self) -> &str {
        &self.surface_id
    }

    fn mount(
        &mut self,
        _ctx: super::types::ComponentContext,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn handle_core_event(
        &mut self,
        _event: &super::types::CoreEvent,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn handle_service_event(
        &mut self,
        _event: &ServiceEvent,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn next_tick_deadline(&self) -> Option<Instant> {
        self.deadline
    }

    fn tick(&mut self) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn wants_render(&self) -> bool {
        false
    }

    fn render(
        &mut self,
        _surface: &mut dyn mesh_core_wayland::ShellSurface,
    ) -> Result<(), super::types::ComponentError> {
        Ok(())
    }

    fn paint(
        &mut self,
        _theme: &mesh_core_theme::Theme,
        _extent: crate::shell::types::SurfaceExtent,
        _canvas: &mut mesh_core_render::SurfaceCanvas,
        _scale: f32,
    ) -> Result<(), super::types::ComponentError> {
        Ok(())
    }

    fn theme_changed(&mut self) -> Result<(), super::types::ComponentError> {
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct DirtyHiddenState {
    pub(super) render_calls: usize,
}

pub(super) struct DirtyHiddenComponent {
    pub(super) surface_id: String,
    pub(super) deadline: Option<Instant>,
    pub(super) state: Arc<Mutex<DirtyHiddenState>>,
}

impl DirtyHiddenComponent {
    pub(super) fn new(
        surface_id: &str,
        deadline: Option<Instant>,
        state: Arc<Mutex<DirtyHiddenState>>,
    ) -> Self {
        Self {
            surface_id: surface_id.to_string(),
            deadline,
            state,
        }
    }
}

impl super::types::ShellComponent for DirtyHiddenComponent {
    fn id(&self) -> &str {
        &self.surface_id
    }

    fn surface_id(&self) -> &str {
        &self.surface_id
    }

    fn mount(
        &mut self,
        _ctx: super::types::ComponentContext,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn handle_core_event(
        &mut self,
        _event: &super::types::CoreEvent,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn handle_service_event(
        &mut self,
        _event: &ServiceEvent,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn wants_tick(&self) -> bool {
        true
    }

    fn next_tick_deadline(&self) -> Option<Instant> {
        self.deadline
    }

    fn tick(&mut self) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn wants_render(&self) -> bool {
        true
    }

    fn render(
        &mut self,
        _surface: &mut dyn mesh_core_wayland::ShellSurface,
    ) -> Result<(), super::types::ComponentError> {
        self.state.lock().unwrap().render_calls += 1;
        Ok(())
    }

    fn paint(
        &mut self,
        _theme: &mesh_core_theme::Theme,
        _extent: crate::shell::types::SurfaceExtent,
        _canvas: &mut mesh_core_render::SurfaceCanvas,
        _scale: f32,
    ) -> Result<(), super::types::ComponentError> {
        Ok(())
    }

    fn theme_changed(&mut self) -> Result<(), super::types::ComponentError> {
        Ok(())
    }
}

pub(super) fn park_reload_deadlines(shell: &mut Shell) {
    // Match the running event loop: unrelated resource jobs wake it through
    // the callback rather than imposing the fallback polling deadline.
    mesh_core_render::set_resource_completion_waker(Some(Arc::new(|| {})));
    let later = Instant::now() + Duration::from_secs(60);
    shell.next_theme_reload_check = later;
    shell.next_shell_settings_reload_check = later;
    shell.next_frontend_reload_check = later;
    shell.next_watch_reconcile = later;
}

pub(super) fn manifest_dependencies(path: &Path) -> String {
    let manifest = std::fs::read_to_string(path).expect("read crate manifest");
    manifest_section(&manifest, "[dependencies]")
}

pub(super) fn manifest_section(manifest: &str, section: &str) -> String {
    let mut output = String::new();
    let mut in_section = false;
    for line in manifest.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            if in_section {
                break;
            }
            in_section = trimmed == section;
            continue;
        }
        if in_section {
            output.push_str(line);
            output.push('\n');
        }
    }
    output
}

/// A root component that records the services delivered to it.
pub(super) struct NamedComponent {
    pub(super) id: String,
    pub(super) seen: Vec<String>,
}

impl NamedComponent {
    pub(super) fn new(id: &str) -> Self {
        Self {
            id: id.to_string(),
            seen: Vec::new(),
        }
    }
}

impl super::types::ShellComponent for NamedComponent {
    fn id(&self) -> &str {
        &self.id
    }

    fn surface_id(&self) -> &str {
        &self.id
    }

    fn mount(&mut self, _ctx: super::types::ComponentContext) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn handle_core_event(&mut self, _event: &super::types::CoreEvent) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn handle_service_event(
        &mut self,
        event: &ServiceEvent,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        if let ServiceEvent::Updated { service, .. } = event {
            self.seen.push(service.clone());
        }
        Ok(Vec::new())
    }

    fn tick(&mut self) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn render(
        &mut self,
        _surface: &mut dyn mesh_core_wayland::ShellSurface,
    ) -> Result<(), super::types::ComponentError> {
        Ok(())
    }

    fn paint(
        &mut self,
        _theme: &mesh_core_theme::Theme,
        _extent: super::types::SurfaceExtent,
        _canvas: &mut mesh_core_render::SurfaceCanvas,
        _scale: f32,
    ) -> Result<(), super::types::ComponentError> {
        Ok(())
    }

    fn wants_render(&self) -> bool {
        false
    }

    fn theme_changed(&mut self) -> Result<(), super::types::ComponentError> {
        Ok(())
    }
}

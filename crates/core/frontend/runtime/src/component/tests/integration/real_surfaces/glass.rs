use super::*;
use crate::component::catalog::FrontendCatalog;
use mesh_core_frontend_shell_adapter::ComponentContext;
mod cpu_timing;
mod dock_shelf;
mod status_scope;
mod launcher;
mod parallax_profile;
mod date_panel;
mod toasts;
mod widget_resize;
mod theme_preview;
use mesh_core_diagnostics::Diagnostics;
use mesh_core_elements::popover::PopoverAnchor;
use mesh_core_frontend::compile_frontend_module;
use mesh_core_theme::{Theme, ThemeModule, ThemeModuleLayer};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../..")
        .canonicalize()
        .unwrap()
}

fn theme() -> Theme {
    themed("liquid-glass", "Liquid Glass")
}

fn themed(name: &str, title: &str) -> Theme {
    let mut pack = shipped_theme_file(name, "theme.css");
    pack.name = title.to_string();
    let material: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root().join("modules/libraries/glass-material/module.json"))
            .unwrap(),
    )
    .unwrap();
    let material: ThemeModule = serde_json::from_value(material["mesh"]["theme"].clone()).unwrap();
    let mut layers = vec![ThemeModuleLayer {
        module_id: "@mesh/glass-material".into(),
        module: material,
        families: Vec::new(),
    }];
    for module in [
        "app-launcher",
        "glass-bar",
        "glass-widgets",
        "glass-dock",
        "glass-dashboard",
        "glass-notifications",
        "glass-wallpapers",
        "level-osd",
    ] {
        let manifest: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(root().join("modules/frontend").join(module).join("module.json"))
                .unwrap(),
        )
        .unwrap();
        let mut module_theme: ThemeModule = serde_json::from_value::<Option<_>>(
            manifest["mesh"]["theme"].clone(),
        )
        .unwrap()
        .unwrap_or_default();
        module_theme.tokens = module_theme
            .tokens
            .into_iter()
            .map(|(key, value)| (mesh_core_theme::module_token_name(&key), value))
            .collect();
        layers.push(ThemeModuleLayer {
            module_id: format!("@mesh/{module}"),
            module: module_theme,
            families: vec!["@mesh/glass-material".into()],
        });
    }
    Theme::compose_layers(
        &default_theme(),
        &pack,
        &format!("@mesh/{name}"),
        "dark",
        layers,
        &HashMap::new(),
    )
    .unwrap()
}

const GLASS_MODULES: [&str; 14] = [
    "focus-timer",
    "volume-mixer",
    "app-launcher",
    "glass-bar",
    "glass-widgets",
    "glass-dock",
    "level-osd",
    "glass-dashboard",
    "glass-wallpapers",
    "wallpaper-carousel",
    "wallpaper-parallax",
    "profile-switcher",
    "profile-menu",
    "material-workspace",
];

/// Compiled glass modules, contracts and locale, shared by every surface the
/// tests mount. Building it compiles every module, so workloads that time a
/// surface open prepare it once outside the measured region.
struct GlassCatalog {
    entries: HashMap<String, FrontendCatalogEntry>,
    interfaces: InterfaceCatalog,
    locale: mesh_core_locale::LocaleEngine,
}

impl GlassCatalog {
    fn new() -> Self {
        let mut entries = HashMap::new();
        for module in GLASS_MODULES {
            let dir = root().join("modules/frontend").join(module);
            let manifest = mesh_core_module::manifest::load_canonical_manifest(&dir)
                .unwrap()
                .manifest;
            let compiled = compile_frontend_module(&manifest, &dir)
                .unwrap_or_else(|error| panic!("{module}: {error}"));
            entries.insert(
                format!("@mesh/{module}"),
                FrontendCatalogEntry {
                    module_dir: dir,
                    compiled: compiled.into(),
                },
            );
        }
        let mut interfaces = InterfaceCatalog::default();
        for interface in [
            "apps",
            "audio",
            "brightness",
            "media",
            "network",
            "notifications",
            "power",
            "tray",
            "system",
            "visualizer",
            "wallpapers",
            "weather",
            "wm",
        ] {
            let path = root()
                .join("modules/interfaces")
                .join(interface)
                .join("module.json");
            let json: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
            let contract = &json["mesh"]["interface"];
            interfaces.register_contract(
                mesh_core_service::contract::parse_interface_contract(
                    contract["name"].as_str().unwrap(),
                    contract["version"].as_str().unwrap(),
                    &contract["contract"],
                )
                .unwrap(),
            );
            interfaces.register_provider(mesh_core_service::InterfaceProvider {
                interface: contract["name"].as_str().unwrap().into(),
                version: Some(contract["version"].as_str().unwrap().into()),
                base_module: None,
                provider_module: "@test/glass-services".into(),
                backend_name: interface.into(),
                priority: 1,
            });
        }
        interfaces.register_contract(
            mesh_core_service::contract::parse_interface_contract(
                "mesh.packages",
                "1.0",
                &serde_json::json!({
                    "state": { "profiles": "string[]", "active_profile": "string", "profile_details": "object" },
                    "methods": { "switch_profile": "(profile_id: string)" }
                }),
            )
            .unwrap(),
        );
        interfaces.register_contract(
            mesh_core_service::contract::parse_interface_contract(
                "mesh.diagnostics",
                "1.0",
                &serde_json::json!({
                    "state": {
                        "issues": "object[]",
                        "error_count": "int",
                        "warning_count": "int",
                        "total": "int",
                        "revision": "string",
                        "reveal_request": "object?"
                    },
                    "methods": { "dismiss": "(id: string)", "reveal": "(id: string)" }
                }),
            )
            .unwrap(),
        );
        interfaces.register_provider(mesh_core_service::InterfaceProvider {
            interface: "mesh.diagnostics".into(),
            version: Some("1.0".into()),
            base_module: None,
            provider_module: "@mesh/shell".into(),
            backend_name: "Shell Diagnostics".into(),
            priority: 1,
        });
        interfaces.register_contract(
            mesh_core_service::contract::parse_interface_contract(
                "mesh.theme",
                "1.0",
                &serde_json::json!({
                    "state": { "backdrop_image": "string?" },
                    "methods": { "set_backdrop_image": "(path: string)" }
                }),
            )
            .unwrap(),
        );
        let mut locale = mesh_core_locale::LocaleEngine::new("en");
        for module in [
            "app-launcher",
            "glass-bar",
            "glass-widgets",
            "glass-dock",
            "level-osd",
            "glass-dashboard",
            "glass-wallpapers",
            "wallpaper-carousel",
            "wallpaper-parallax",
            "material-workspace",
        ] {
            let path = root()
                .join("modules/frontend")
                .join(module)
                .join("config/i18n/en.json");
            let catalog: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
            locale.load_module_catalog(
                &format!("@mesh/{module}"),
                mesh_core_locale::compile_catalog("en", &catalog),
            );
        }
        Self {
            entries,
            interfaces,
            locale,
        }
    }

    fn mount(&self, name: &str) -> FrontendSurfaceComponent {
        self.mount_instance(name, &format!("@mesh/{name}"))
    }

    fn mount_instance(&self, name: &str, instance: &str) -> FrontendSurfaceComponent {
        let id = format!("@mesh/{name}");
        let entry = self.entries[&id].clone();
        let catalog = FrontendCatalog {
            modules: self.entries.clone(),
            ..Default::default()
        };
        let mut component = FrontendSurfaceComponent::new_for_test(
            (*entry.compiled).clone(),
            entry.module_dir,
            catalog,
            self.interfaces.clone(),
            test_settings_store(),
        );
        component = component.with_instance_id(instance);
        component.locale = self.locale.snapshot();
        component
            .mount(ComponentContext {
                component_id: instance.into(),
                surface_id: instance.into(),
                diagnostics: Diagnostics::new(id),
            })
            .unwrap();
        component.visible = true;
        component
    }
}

fn host(name: &str) -> FrontendSurfaceComponent {
    GlassCatalog::new().mount(name)
}

fn paint(component: &mut FrontendSurfaceComponent, width: u32, height: u32) -> PixelBuffer {
    let mut pixels = PixelBuffer::new(width, height);
    // As in the shell, a root that fills the output lays out into the size
    // the compositor configures rather than its own measurement.
    let fills_output = component.surface_fills_output;
    component
        .paint_raster(
            &theme(),
            SurfaceExtent::unpadded(width, height).bound_by_compositor(fills_output),
            &mut pixels,
            1.0,
        )
        .unwrap();
    assert_no_error_placeholder(component);
    pixels
}

fn reference(component: &FrontendSurfaceComponent, name: &str) -> String {
    first_node_with_ref(component.last_tree.as_ref().unwrap(), name)
        .unwrap_or_else(|| panic!("missing {name}"))
        .mesh_key()
        .unwrap()
        .to_owned()
}

fn press(component: &mut FrontendSurfaceComponent, name: &str, width: u32, height: u32) {
    component.focused_key = Some(reference(component, name));
    component
        .handle_input(
            &theme(),
            width,
            height,
            ComponentInput::KeyPressed {
                key: "Enter".into(),
                modifiers: Default::default(),
            },
        )
        .unwrap();
    paint(component, width, height);
}

fn update(component: &mut FrontendSurfaceComponent, service: &str, payload: serde_json::Value) {
    component
        .handle_service_event(&ServiceEvent::Updated {
            service: service.into(),
            source_module: "@test/glass-services".into(),
            payload,
        })
        .unwrap();
}

#[test]
fn desktop_rail_launchers_open_inward() {
    let catalog = GlassCatalog::new();
    for (module, direction) in [
        ("glass-bar", PopoverAnchor::Right),
        ("glass-dock", PopoverAnchor::Left),
    ] {
        let mut component = catalog.mount(module);
        let mut settings = component.settings.clone();
        Arc::make_mut(&mut settings).set_namespace(
            &format!("@mesh/{module}"),
            serde_json::json!({"props":{"global":{"desktop_layout":"rail"}}}),
        );
        component.apply_settings(&settings).unwrap();
        paint(&mut component, 74, 868);
        press(&mut component, "glassLauncher", 74, 868);
        let requests = component.child_surface_requests();
        assert_eq!(requests.len(), 1, "{module}");
        assert_eq!(requests[0].placement.anchor, direction);
    }
}

#[test]
fn level_osd_ignores_initial_samples_then_reports_changes() {
    let mut component = host("level-osd");
    component.visible = false;
    let send_level = |component: &mut FrontendSurfaceComponent, level| {
        let mut requests = component
            .handle_service_event(&ServiceEvent::Updated {
                service: "mesh.brightness".into(),
                source_module: "@test/glass-services".into(),
                payload: serde_json::json!({"available":true,"level":level}),
            })
            .unwrap();
        requests.extend(component.settle_effects_offscreen().unwrap());
        requests
    };
    assert!(send_level(&mut component, 30.0).is_empty());
    assert!(matches!(
        send_level(&mut component, 68.0).as_slice(),
        [CoreRequest::ShowSurface { surface_id }] if surface_id == "@mesh/level-osd"
    ));
    component.visible = true;
    paint(&mut component, 320, 54);
    assert!(rendered_text(&component).iter().any(|value| value == "68%"));
}

#[test]
fn liquid_glass_popup_anchor_geometry_stays_near_triggers() {
    let catalog = GlassCatalog::new();
    for (name, trigger, height) in [
        ("glass-bar", "glassControls", 58),
        ("glass-dock", "glassLauncher", 114),
    ] {
        let mut component = catalog.mount(name);
        paint(&mut component, 2880, height);
        press(&mut component, trigger, 2880, height);
        let requests = component.child_surface_requests();
        assert_eq!(requests.len(), 1);
        let request = &requests[0];
        let trigger_node =
            first_node_with_ref(component.last_tree.as_ref().unwrap(), trigger).unwrap();
        assert_eq!(
            request.anchor_rect,
            (
                trigger_node.layout.x.floor() as i32,
                trigger_node.layout.y.floor() as i32,
                trigger_node.layout.width.ceil() as i32,
                trigger_node.layout.height.ceil() as i32,
            )
        );
        let (left, top, right, bottom) = request.content_padding;
        let config = mesh_core_presentation::PopupConfig {
            parent_surface_id: name.into(),
            placement: mesh_core_presentation::PopupPlacement {
                anchor_rect: request.anchor_rect,
                size: (
                    request.content_size.0 + left + right,
                    request.content_size.1 + top + bottom,
                ),
                ..Default::default()
            },
            padding: mesh_core_presentation::SurfacePadding {
                left,
                top,
                right,
                bottom,
            },
            input_passthrough: false,
            grab: false,
            grab_identity: None,
        };
        let geometry = config.window_geometry();
        assert_eq!(
            (geometry.width, geometry.height),
            request.content_size,
            "{name}: paint reserves must not enlarge constrained popup geometry"
        );
        assert_eq!((geometry.x, geometry.y), (left, top));
    }
}

#[test]
fn glass_music_island_opens_from_the_bar_and_seeks_the_current_track() {
    let mut component = host("glass-bar");
    update(
        &mut component,
        "mesh.media",
        serde_json::json!({"available":true,"playback_state":"paused","player":"test","title":"Track","artist":"Artist","position":10,"length":200}),
    );
    paint(&mut component, 1280, 100);
    assert!(component.child_surface_requests().is_empty());
    press(&mut component, "musicIsland", 1280, 100);
    let requests = component.child_surface_requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].content_size.0 >= 360);
    assert!(requests[0].content_size.1 >= 140);
    let seek = reference(&component, "islandSeek");
    let tree = component.last_tree.take().unwrap();
    let requests = component
        .call_node_handler(&tree, &seek, "change", &[serde_json::json!(37)])
        .unwrap();
    assert!(requests.iter().any(|request| service_request_parts(request)
        .is_some_and(|(service, method, args)| service == "mesh.media"
            && method == "seek" && args["position"].as_f64() == Some(37.0))));
}

#[test]
fn liquid_glass_calendar_and_controls_are_promoted_local_popovers() {
    let mut component = host("glass-bar");
    paint(&mut component, 1920, 100);
    assert!(component.child_surface_requests().is_empty());
    press(&mut component, "glassCalendar", 1920, 100);
    let requests = component.child_surface_requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].content_size.0 >= 700);
    assert!(requests[0].content_size.1 >= 500);
    component
        .handle_input(
            &theme(),
            1920,
            100,
            ComponentInput::KeyPressed {
                key: "Escape".into(),
                modifiers: Default::default(),
            },
        )
        .unwrap();
    paint(&mut component, 1920, 100);
    assert!(component.child_surface_requests().is_empty());
    update(
        &mut component,
        "mesh.audio",
        serde_json::json!({"available":true,"percent":50,"muted":false}),
    );
    update(
        &mut component,
        "mesh.brightness",
        serde_json::json!({"available":true,"level":70}),
    );
    press(&mut component, "glassControls", 1920, 100);
    assert_eq!(component.child_surface_requests().len(), 1);
    preview(&mut component, 1920, 100, "controls");
    for (reference_name, interface, command, field) in [
        ("glassVolume", "mesh.audio", "set_volume", "percent"),
        ("glassBrightness", "mesh.brightness", "set", "level"),
    ] {
        let key = reference(&component, reference_name);
        let tree = component.last_tree.take().unwrap();
        let requests = component
            .call_node_handler(&tree, &key, "change", &[serde_json::json!(37)])
            .unwrap();
        component.last_tree = Some(tree);
        assert!(
            requests
                .iter()
                .any(|request| service_request_parts(request).is_some_and(
                    |(service, method, args)| service == interface
                        && method == command
                        && args[field] == 37
                )),
            "{requests:?}"
        );
    }
}

/// Opening the launcher with the pointer puts focus in its search field, so
/// typing searches at once; the ring stays hidden until a key is pressed.
#[test]
fn pointer_opened_launcher_focuses_its_search_field() {
    let clock = mesh_core_scripting::clock::ManualClock::hold();
    let mut component = host("glass-dock");
    // The entrance would still be moving the launcher when it is pressed.
    reduce_motion(&mut component);
    paint(&mut component, 1920, 180);
    clock.advance(Duration::from_secs(1));
    paint(&mut component, 1920, 180);
    let tree = component.last_tree.as_ref().unwrap();
    let launcher = first_node_with_ref(tree, "glassLauncher").unwrap().layout;
    let (x, y) = (
        launcher.x + launcher.width / 2.0,
        launcher.y + launcher.height / 2.0,
    );
    for pressed in [true, false] {
        component
            .handle_input(
                &theme(),
                1920,
                180,
                ComponentInput::PointerButton {
                    x,
                    y,
                    button: mesh_core_wayland::PRIMARY_POINTER_BUTTON,
                    pressed,
                },
            )
            .unwrap();
        paint(&mut component, 1920, 180);
    }
    paint(&mut component, 1920, 180);
    let tree = component.last_tree.as_ref().unwrap();
    let search = first_node_by_class(tree, "search").unwrap();
    assert_eq!(component.focused_key.as_deref(), search.mesh_key());
    assert_eq!(component.focus_visible_key, None);
}

/// Typing into the launcher search filters its list on the retained tree:
/// the edit re-projects the field and patches the bindings that read the
/// query, without rebuilding the dock.
#[test]
fn launcher_search_filters_without_rebuilding_the_tree() {
    let mut component = host("glass-dock");
    paint(&mut component, 1920, 180);
    update(&mut component, "mesh.apps", glass_apps_payload(2, 12));
    paint(&mut component, 1920, 180);
    press(&mut component, "glassLauncher", 1920, 180);
    std::thread::sleep(Duration::from_millis(600));
    paint(&mut component, 1920, 180);
    let count = |component: &FrontendSurfaceComponent| {
        first_node_by_class(component.last_tree.as_ref().unwrap(), "count")
            .and_then(|node| node.attributes.get(Prop::Content).cloned())
    };
    assert_eq!(count(&component).as_deref(), Some("12"));
    let search = first_node_by_class(component.last_tree.as_ref().unwrap(), "search")
        .unwrap()
        .mesh_key()
        .unwrap()
        .to_owned();
    component.focused_key = Some(search);
    component.set_profiling_enabled(true);
    component.take_profiling_records();
    component
        .handle_input(&theme(), 1920, 180, ComponentInput::TextInput { text: "a".into() })
        .unwrap();
    paint(&mut component, 1920, 180);
    assert_eq!(count(&component).as_deref(), Some("12"));
    assert!(
        !component
            .take_profiling_records()
            .iter()
            .any(|record| record.stage == mesh_core_debug::ProfilingStage::TreeBuild),
        "a keystroke must not rebuild the tree"
    );
    // "Application 1", "Application 10", "Application 11".
    component
        .handle_input(&theme(), 1920, 180, ComponentInput::TextInput { text: "pplication 1".into() })
        .unwrap();
    paint(&mut component, 1920, 180);
    assert_eq!(count(&component).as_deref(), Some("3"));
}

/// Filtering reuses the rows that stay, in the whole and in the windowed
/// launcher, and gives the nodes a full rebuild gives.
#[test]
fn filtered_launcher_reuses_the_rows_that_stay() {
    use crate::component::tests::invalidation::row_reuse::assert_same_nodes;
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    for (installed, most_built) in [(90, [6, 85]), (300, [25, 25])] {
        let mut launchers = [host("glass-dock"), host("glass-dock")];
        launchers[1].force_full_template_build = true;
        for component in &mut launchers {
            paint(component, 1920, 180);
            update(component, "mesh.apps", glass_apps_payload(6, installed));
            paint(component, 1920, 180);
            press(component, "glassLauncher", 1920, 180);
            for _ in 0..3 {
                paint(component, 1920, 180);
            }
            component.set_profiling_enabled(true);
        }
        let backspace = ComponentInput::TextDelete {
            before_bytes: 1,
            after_bytes: 0,
        };
        let text = |text: &str| ComponentInput::TextInput { text: text.into() };
        for (step, input) in [text("n 2"), backspace.clone(), text("1"), backspace]
            .into_iter()
            .enumerate()
        {
            let mut built = [0, 0];
            for (component, built) in launchers.iter_mut().zip(&mut built) {
                let tree = component.last_tree.as_ref().unwrap();
                let search = first_node_by_class(tree, "search").unwrap().mesh_key().unwrap();
                component.focused_key = Some(search.to_owned());
                component.handle_input(&theme(), 1920, 180, input.clone()).unwrap();
                let _ = component.take_invalidation_snapshot();
                paint(component, 1920, 180);
                *built = component
                    .take_invalidation_snapshot()
                    .unwrap()
                    .node_visits["row_build"];
            }
            let [reused, rebuilt] = &launchers;
            let case = format!("{installed} apps, step {step}");
            assert_same_nodes(
                reused.last_tree.as_ref().unwrap(),
                rebuilt.last_tree.as_ref().unwrap(),
                &case,
            );
            assert!(built[0] <= most_built[step % 2], "{case}: {built:?} rows built");
        }
    }
}

/// Per-keystroke cost of filtering a 300-app launcher: each character
/// re-filters the list and repaints the popup.
#[test]
#[ignore = "release-only launcher typing profile"]
fn launcher_typing_profile() {
    let mut component = host("glass-dock");
    paint(&mut component, 1920, 180);
    // MESH_TYPING_APPS sets how many apps are installed; below 100 the
    // launcher builds every row.
    let apps = std::env::var("MESH_TYPING_APPS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(300);
    update(&mut component, "mesh.apps", glass_apps_payload(6, apps));
    paint(&mut component, 1920, 180);
    press(&mut component, "glassLauncher", 1920, 180);
    std::thread::sleep(Duration::from_millis(600));
    paint(&mut component, 1920, 180);
    // One theme and one retained buffer, as the shell keeps them.
    let theme = theme();
    let mut pixels = PixelBuffer::new(1920, 180);
    let mut frame = |component: &mut FrontendSurfaceComponent| {
        component
            .paint_raster(&theme, SurfaceExtent::unpadded(1920, 180), &mut pixels, 1.0)
            .unwrap();
    };
    frame(&mut component);
    let mut times = Vec::new();
    // MESH_TYPING_ROUNDS repeats the query, deleting it between rounds, for
    // a profiler to sample.
    // MESH_TYPING_QUERY replaces the typed query.
    // MESH_TYPING_STAGES prints the last round's paint stages per keystroke.
    let query = std::env::var("MESH_TYPING_QUERY").unwrap_or_else(|_| "applic 21".into());
    let rounds: usize = std::env::var("MESH_TYPING_ROUNDS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(1);
    for round in 0..rounds {
        if round > 0 {
            for _ in 0..query.chars().count() {
                component
                    .handle_input(
                        &theme,
                        1920,
                        180,
                        ComponentInput::TextDelete {
                            before_bytes: 1,
                            after_bytes: 0,
                        },
                    )
                    .unwrap();
                frame(&mut component);
            }
            times.clear();
        }
    for character in query.chars() {
        let allocation_start = mesh_core_debug::allocation::snapshot();
        let started = std::time::Instant::now();
        let tree = component.last_tree.as_ref().unwrap();
        let search = first_node_by_class(tree, "search").unwrap().mesh_key().unwrap().to_owned();
        component.focused_key = Some(search);
        component
            .handle_input(
                &theme,
                1920,
                180,
                ComponentInput::TextInput {
                    text: character.to_string(),
                },
            )
            .unwrap();
        let handled = started.elapsed().as_secs_f64() * 1000.0;
        component.set_profiling_enabled(true);
        let _ = component.take_profiling_records();
        frame(&mut component);
        let allocations = mesh_core_debug::allocation::snapshot().saturating_delta(allocation_start);
        // MESH_TYPING_STAGES prints each keystroke's paint stages.
        if std::env::var_os("MESH_TYPING_STAGES").is_some() && round + 1 == rounds {
            if mesh_core_debug::allocation::profiling_available() {
                eprintln!(
                    "launcher {character:?}: {} allocations, {} bytes",
                    allocations.allocation_count, allocations.allocated_bytes
                );
            }
            super::navigation_profile::dump_stages(
                &format!("keystroke {character:?}"),
                component.take_profiling_records(),
                1,
            );
        }
        let visits = component
            .take_invalidation_snapshot()
            .map(|snapshot| {
                let mut visits: Vec<_> = snapshot
                    .node_visits
                    .iter()
                    .filter(|(pass, count)| **count > 50 || *pass == "row_build")
                    .map(|(pass, count)| format!("{pass}={count}"))
                    .collect();
                visits.sort();
                visits.join(" ")
            })
            .unwrap_or_default();
        component.set_profiling_enabled(false);
        let total = started.elapsed().as_secs_f64() * 1000.0;
        let count = component
            .last_tree
            .as_ref()
            .and_then(|tree| first_node_by_class(tree, "count"))
            .and_then(|node| node.attributes.get(Prop::Content).cloned());
        eprintln!(
            "keystroke {character:?}: input {handled:.1} ms, total {total:.1} ms, count {count:?}; {visits}"
        );
        times.push(total);
    }
    }
    fn cells(node: &mesh_core_elements::WidgetNode) -> usize {
        usize::from(node.class_tokens().iter().any(|class| class == "cell" || class == "app"))
            + node.children.iter().map(cells).sum::<usize>()
    }
    let shown = component.last_tree.as_ref().map(cells).unwrap_or_default();
    eprintln!("MESH_PERF launcher_typing keystroke_ms={times:.2?} shown_apps={shown}");
}

#[test]
fn launcher_layout_switch_animates_the_panel_inside_one_popup_envelope() {
    // Layout lands on the list at once, so the grid never re-wraps mid-flight;
    // only the painted panel narrows. The popup is reconfigured once for the
    // animation's envelope and once when it settles, never per frame.
    let mut component = host("glass-dock");
    paint(&mut component, 1920, 180);
    update(&mut component, "mesh.apps", glass_apps_payload(4, 24));
    paint(&mut component, 1920, 180);
    press(&mut component, "glassLauncher", 1920, 180);
    std::thread::sleep(Duration::from_millis(600));
    paint(&mut component, 1920, 180);
    let launcher = |component: &FrontendSurfaceComponent| {
        first_node_by_class(component.last_tree.as_ref().unwrap(), "launcher")
            .unwrap()
            .clone()
    };
    assert_eq!(launcher(&component).layout.width, 560.0);
    let settled = component.child_surface_requests()[0].clone();
    let list_button = first_node_by_class(component.last_tree.as_ref().unwrap(), "view")
        .unwrap()
        .mesh_key()
        .unwrap()
        .to_owned();
    let tree = component.last_tree.take().unwrap();
    component
        .call_node_handler(&tree, &list_button, "click", &[])
        .unwrap();
    component.last_tree = Some(tree);
    let mut painted_widths = Vec::new();
    let mut popup_sizes = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    loop {
        paint(&mut component, 1920, 180);
        let panel = launcher(&component);
        assert_eq!(panel.layout.width, 380.0, "layout is final on every frame");
        painted_widths.push(panel.paint_layout().width);
        let request = component.child_surface_requests()[0].clone();
        let (left, top, right, bottom) = request.content_padding;
        let padded = (
            request.content_size.0 + left + right,
            request.content_size.1 + top + bottom,
        );
        if popup_sizes.last() != Some(&(request.content_size, padded)) {
            popup_sizes.push((request.content_size, padded));
        }
        if panel.paint_geometry.is_none() || std::time::Instant::now() > deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(16));
    }
    // The painted panel can land on its final box before its track ends:
    // samples snap to device pixels. The envelope ends with the track, on the
    // frame after the last animated one.
    loop {
        let animating = !component.layout_animator.is_idle();
        paint(&mut component, 1920, 180);
        let request = component.child_surface_requests()[0].clone();
        let (left, top, right, bottom) = request.content_padding;
        let padded = (
            request.content_size.0 + left + right,
            request.content_size.1 + top + bottom,
        );
        if popup_sizes.last() != Some(&(request.content_size, padded)) {
            popup_sizes.push((request.content_size, padded));
        }
        if !animating || std::time::Instant::now() > deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(16));
    }
    assert!(painted_widths.len() > 2, "the switch animates: {painted_widths:?}");
    assert!(painted_widths[0] > 500.0, "it starts from the grid: {painted_widths:?}");
    assert!(
        painted_widths.windows(2).all(|pair| pair[1] <= pair[0]),
        "the painted panel narrows monotonically: {painted_widths:?}"
    );
    assert_eq!(*painted_widths.last().unwrap(), 380.0);
    assert!(
        popup_sizes.len() <= 2,
        "the popup is sized once for the envelope and once when it settles: {popup_sizes:?}"
    );
    let (content, padded) = popup_sizes[0];
    assert!(content.0 < 520, "the popup content is the list's final box: {content:?}");
    assert!(
        padded.0 >= settled.content_size.0,
        "the envelope covers the grid's width: {padded:?} vs {settled:?}"
    );
    let (final_content, final_padded) = *popup_sizes.last().unwrap();
    assert!(final_padded.0 < 520 + settled.content_padding.0 + settled.content_padding.2);
    assert_eq!(final_content, content);
}

#[test]
fn liquid_glass_launcher_keeps_results_viewport_with_many_apps() {
    let mut component = host("glass-dock");
    Arc::make_mut(&mut component.settings)
        .set_namespace("shell", serde_json::json!({"motion":{"reduced":true}}));
    component.motion_policy.reduced_motion = true;
    paint(&mut component, 1920, 180);
    let installed: Vec<_> = (0..100)
        .map(|index| {
            serde_json::json!({
                "id": format!("app-{index}"), "name": format!("Application {index}"),
                "icon": "", "pinned": false, "running": false, "focused": false, "windows": 0
            })
        })
        .collect();
    update(
        &mut component,
        "mesh.apps",
        serde_json::json!({"available": true, "installed": installed, "apps": []}),
    );
    paint(&mut component, 1920, 180);
    press(&mut component, "glassLauncher", 1920, 180);
    paint(&mut component, 1920, 180);
    let tree = component.last_tree.as_ref().unwrap();
    let shell = first_node_by_class(tree, "launcher-shell").unwrap();
    let results = first_node_by_class(tree, "results").unwrap();
    let grid = first_node_by_class(tree, "app-grid").unwrap();
    assert_eq!(results.layout.height, 336.0);
    assert!(
        grid.layout.height > results.layout.height * 2.0,
        "{:?}",
        grid.layout
    );
    assert!(shell.layout.height < 600.0, "{:?}", shell.layout);
    let results_layout = results.layout;
    let scroll_x = results.layout.x - shell.layout.x + 40.0;
    let scroll_y = results.layout.y - shell.layout.y + 40.0;
    let request = component
        .child_surface_requests()
        .into_iter()
        .next()
        .unwrap();
    assert!(request.content_size.1 < 600, "{request:?}");
    assert!(
        request.content_padding.1 < request.content_size.1
            && request.content_padding.3 < request.content_size.1,
        "clipped rows must not pad the popup: {request:?}"
    );
    let (pad_left, pad_top, pad_right, pad_bottom) = request.content_padding;
    let popup_size = (
        request.content_size.0 + pad_left + pad_right,
        request.content_size.1 + pad_top + pad_bottom,
    );
    let content_offset = (pad_left, pad_top);
    let input_offset = (pad_left as f32, pad_top as f32);
    let scroll_x = scroll_x + input_offset.0;
    let scroll_y = scroll_y + input_offset.1;
    let viewport = (
        results.layout.x - shell.layout.x + input_offset.0,
        results.layout.y - shell.layout.y + input_offset.1,
        results.layout.width,
        results.layout.height,
    );
    let initial_max = results.resolved_scroll_metrics().max_y;
    component
        .handle_child_surface_input(
            &request.node_key,
            &theme(),
            popup_size.0,
            popup_size.1,
            input_offset,
            ComponentInput::PointerMove {
                x: scroll_x,
                y: scroll_y,
            },
        )
        .unwrap();
    paint(&mut component, 1920, 180);
    let mut popup_pixels = PixelBuffer::new(popup_size.0, popup_size.1);
    component
        .paint_child_surface_raster(
            &request.node_key,
            &mut popup_pixels,
            1.0,
            content_offset,
            false,
        )
        .unwrap();
    let baseline = popup_pixels.data().to_vec();
    let mut previous = 0.0;
    for step in 0..24 {
        let dy = if step < 12 { -28.0 } else { 28.0 };
        component
            .handle_child_surface_input(
                &request.node_key,
                &theme(),
                popup_size.0,
                popup_size.1,
                input_offset,
                ComponentInput::TwoFingerScroll {
                    x: scroll_x,
                    y: scroll_y,
                    dx: 0.0,
                    dy,
                },
            )
            .unwrap();
        paint(&mut component, 1920, 180);
        let tree = component.last_tree.as_ref().unwrap();
        let results = first_node_by_class(tree, "results").unwrap();
        let metrics = results.resolved_scroll_metrics();
        assert_eq!(results.layout, results_layout);
        assert_eq!(metrics.max_y, initial_max, "step {step}");
        let expected = (previous - dy).clamp(0.0, initial_max);
        assert_eq!(metrics.y, expected, "step {step}");
        previous = metrics.y;
        assert_eq!(
            component.child_surface_requests()[0].content_size,
            request.content_size
        );
        assert_eq!(
            component.child_surface_requests()[0].content_padding,
            request.content_padding,
            "scrolling must not reposition the popup buffer, step {step}"
        );
        component
            .paint_child_surface_raster(
                &request.node_key,
                &mut popup_pixels,
                1.0,
                content_offset,
                false,
            )
            .unwrap();
        for y in 0..popup_size.1 {
            for x in 0..popup_size.0 {
                if x as f32 >= viewport.0
                    && (x as f32) < viewport.0 + viewport.2
                    && y as f32 >= viewport.1
                    && (y as f32) < viewport.1 + viewport.3
                {
                    continue;
                }
                let index = ((y * popup_size.0 + x) * 4) as usize;
                assert_eq!(
                    &popup_pixels.data()[index..index + 4],
                    &baseline[index..index + 4],
                    "outside viewport at {x},{y}, step {step}"
                );
            }
        }
    }
    Arc::make_mut(&mut component.settings)
        .set_namespace("shell", serde_json::json!({"motion":{"reduced":false}}));
    component.motion_policy.reduced_motion = false;
    for _ in 0..3 {
        component
            .handle_child_surface_input(
                &request.node_key,
                &theme(),
                popup_size.0,
                popup_size.1,
                input_offset,
                ComponentInput::TwoFingerScroll {
                    x: scroll_x,
                    y: scroll_y,
                    dx: 0.0,
                    dy: -24.0,
                },
            )
            .unwrap();
    }
    paint(&mut component, 1920, 180);
    let tree = component.last_tree.as_ref().unwrap();
    let results = first_node_by_class(tree, "results").unwrap();
    let direct = results.resolved_scroll_metrics().y;
    let inertia = component.scroll_inertia[&results.id];
    component.advance_scroll_inertia(inertia.last_input + Duration::from_millis(60));
    paint(&mut component, 1920, 180);
    let results = first_node_by_class(component.last_tree.as_ref().unwrap(), "results").unwrap();
    assert!(
        results.resolved_scroll_metrics().y > direct,
        "momentum should keep moving the popup"
    );
    let mut pixels = PixelBuffer::new(popup_size.0, popup_size.1);
    assert!(component
        .paint_child_surface_raster(&request.node_key, &mut pixels, 1.0, content_offset, false)
        .unwrap());
}

#[test]
fn liquid_glass_dock_search_and_neighbor_magnification_work() {
    let mut component = host("glass-dock");
    update(
        &mut component,
        "mesh.apps",
        serde_json::json!({"available":true,"apps":[
            {"id":"browser","name":"Browser","icon":"","pinned":true,"running":true,"focused":true,"windows":1},
            {"id":"terminal","name":"Terminal","icon":"","pinned":true,"running":false,"focused":false,"windows":0}
        ]}),
    );
    paint(&mut component, 1920, 180);
    let browser = reference(&component, "browser");
    let (left, top, right, bottom) =
        find_node_bounds_by_key(component.last_tree.as_ref().unwrap(), &browser, 0.0, 0.0).unwrap();
    component
        .handle_input(
            &theme(),
            1920,
            180,
            ComponentInput::PointerMove {
                x: (left + right) / 2.0,
                y: (top + bottom) / 2.0,
            },
        )
        .unwrap();
    paint(&mut component, 1920, 180);
    assert!(first_node_by_class(component.last_tree.as_ref().unwrap(), "tile-neighbor").is_some());
    press(&mut component, "glassLauncher", 1920, 180);
    assert_eq!(component.child_surface_requests().len(), 1);
    preview(&mut component, 1920, 180, "launcher");
    let tree = component.last_tree.as_ref().unwrap();
    let search = first_node_by_class(tree, "search")
        .expect("search input")
        .mesh_key()
        .unwrap()
        .to_owned();
    component.focused_key = Some(search);
    component
        .handle_input(
            &theme(),
            1920,
            180,
            ComponentInput::TextInput {
                text: "term".into(),
            },
        )
        .unwrap();
    paint(&mut component, 1920, 180);
    let texts = rendered_text(&component);
    assert!(texts.iter().any(|text| text == "Terminal"));
    assert!(!texts.iter().any(|text| text == "Browser"));
}

#[test]
fn wallpaper_picker_keeps_its_size_and_centres_the_focused_card() {
    for (width, height) in [(1920, 1080), (1280, 800)] {
        picker_geometry_is_stable(width, height);
    }
}

fn picker_geometry_is_stable(width: u32, height: u32) {
    let mut component = host("glass-wallpapers");
    let wallpapers: Vec<_> = ["forest", "tree", "lake", "dusk", "night"]
        .iter()
        .map(|name| {
            serde_json::json!({
                "path": format!("/walls/{name}.png"),
                "name": name,
                "thumbnail": "",
                "color": "#334455",
            })
        })
        .collect();
    update(
        &mut component,
        "mesh.wallpapers",
        serde_json::json!({"available": true, "directory": "/walls", "wallpapers": wallpapers}),
    );
    let mut geometry = Vec::new();
    for step in 0..7 {
        paint(&mut component, width, height);
        let tree = component.last_tree.as_ref().unwrap();
        let picker = first_node_by_class(tree, "picker").unwrap().layout;
        let focused = first_node_by_class(tree, "card-focused").unwrap().layout;
        geometry.push((step, picker, focused));
        let next = first_node_by_class(tree, "arrow-next")
            .unwrap()
            .mesh_key()
            .unwrap()
            .to_owned();
        component.focused_key = Some(next);
        component
            .handle_input(
                &theme(),
                width,
                height,
                ComponentInput::KeyPressed {
                    key: "Enter".into(),
                    modifiers: Default::default(),
                },
            )
            .unwrap();
    }
    let (_, picker, focused) = geometry[0];
    let picker_centre = picker.x + picker.width / 2.0;
    assert!(
        (focused.x + focused.width / 2.0 - picker_centre).abs() < 1.0,
        "{width}: focused card is centred: {focused:?} in {picker:?}"
    );
    for &(step, other_picker, other_focused) in &geometry[1..] {
        assert_eq!(
            (
                other_picker.x,
                other_picker.y,
                other_picker.width,
                other_picker.height
            ),
            (picker.x, picker.y, picker.width, picker.height),
            "{width}: picker geometry changed at step {step}"
        );
        assert_eq!(
            (other_focused.x, other_focused.width),
            (focused.x, focused.width),
            "{width}: focused card moved at step {step}"
        );
    }
}

fn carousel_cards(node: &WidgetNode, cards: &mut Vec<WidgetNode>) {
    if first_node_by_class(node, "card").is_some_and(|card| std::ptr::eq(card, node)) {
        cards.push(node.clone());
        return;
    }
    for child in &node.children {
        carousel_cards(child, cards);
    }
}

fn carousel_state(component: &FrontendSurfaceComponent) -> (WidgetNode, Vec<WidgetNode>) {
    let tree = component.last_tree.as_ref().unwrap();
    let stage = first_node_by_class(tree, "stage").unwrap().clone();
    let mut cards = Vec::new();
    carousel_cards(&stage, &mut cards);
    (stage, cards)
}

fn card_label(card: &WidgetNode) -> String {
    card.attributes
        .get(Prop::AriaLabel)
        .cloned()
        .unwrap_or_default()
}

#[test]
fn wallpaper_carousel_centres_the_selection_and_slides_its_cards() {
    let (width, height) = (1920, 1080);
    let mut component = host("wallpaper-carousel");
    let wallpapers: Vec<_> = ["forest", "tree", "lake", "dusk", "night"]
        .iter()
        .map(|name| {
            serde_json::json!({
                "path": format!("/walls/{name}.png"),
                "name": name,
                "thumbnail": "",
                "panorama": "",
                "color": "",
            })
        })
        .collect();
    update(
        &mut component,
        "mesh.wallpapers",
        serde_json::json!({"available": true, "directory": "/walls", "wallpapers": wallpapers}),
    );
    paint(&mut component, width, height);
    let (stage, cards) = carousel_state(&component);
    // Five wallpapers: two visible cards each side plus one transparent buffer.
    assert_eq!(
        cards.len(),
        7,
        "{:?}",
        cards.iter().map(card_label).collect::<Vec<_>>()
    );
    let selected = first_node_by_class(&stage, "card-selected").unwrap();
    let centre = selected.layout.x
        + selected.computed_style.transform.translate_x
        + selected.layout.width / 2.0;
    assert!(
        (centre - (stage.layout.x + stage.layout.width / 2.0)).abs() < 1.0,
        "selected card is centred: {centre} in {:?}",
        stage.layout
    );
    assert!(card_label(selected).contains("forest"));
    let ranks: Vec<f32> = cards
        .iter()
        .map(|card| card.computed_style.transform.scale_x)
        .collect();
    assert!(ranks[3] > ranks[2] && ranks[2] > ranks[1], "{ranks:?}");

    // Stepping selects the next card; its node slides into the centre
    // rather than being replaced.
    let next = cards[4].mesh_key().unwrap().to_owned();
    let start_x = cards[4].computed_style.transform.translate_x;
    let rest_x = cards[3].computed_style.transform.translate_x;
    component
        .handle_input(
            &theme(),
            width,
            height,
            ComponentInput::KeyPressed {
                key: "ArrowRight".into(),
                modifiers: Default::default(),
            },
        )
        .unwrap();
    paint(&mut component, width, height);
    let (stage, cards) = carousel_state(&component);
    let selected = first_node_by_class(&stage, "card-selected").unwrap();
    assert_eq!(selected.mesh_key(), Some(next.as_str()));
    assert!(card_label(selected).contains("tree"));
    assert_eq!(cards.len(), 7);
    assert!(!component.transitions.is_empty(), "the strip must animate");
    let mid_x = selected.computed_style.transform.translate_x;
    assert!(
        (mid_x - start_x).abs() < (rest_x - start_x).abs() / 2.0,
        "first frame is near the old position: {start_x} -> {mid_x} (rest {rest_x})"
    );

    // Wrapping: four more steps forward lands back on the first wallpaper.
    for _ in 0..4 {
        component
            .handle_input(
                &theme(),
                width,
                height,
                ComponentInput::KeyPressed {
                    key: "ArrowRight".into(),
                    modifiers: Default::default(),
                },
            )
            .unwrap();
        paint(&mut component, width, height);
    }
    let (stage, _) = carousel_state(&component);
    assert!(card_label(first_node_by_class(&stage, "card-selected").unwrap()).contains("forest"));
}

fn sample_wallpapers(count: usize) -> serde_json::Value {
    let wallpapers: Vec<_> = (0..count)
        .map(|index| {
            serde_json::json!({
                "path": format!("/walls/w{index:02}.png"),
                "name": format!("w{index:02}"),
                "thumbnail": "",
                "panorama": "",
                "color": "",
            })
        })
        .collect();
    serde_json::json!({"available": true, "directory": "/walls", "wallpapers": wallpapers})
}

#[test]
fn wallpaper_parallax_shows_five_slanted_cards_with_panning_pictures() {
    let (width, height) = (1920, 1080);
    let mut component = host("wallpaper-parallax");
    update(&mut component, "mesh.wallpapers", sample_wallpapers(9));
    paint(&mut component, width, height);
    let (stage, cards) = carousel_state(&component);
    // Two visible cards each side of the selection plus one buffer each.
    assert_eq!(cards.len(), 7);
    // The stage carries the slant, the strip the cards' positions and each
    // card its scale.
    let (left, slot) = parallax_slots(&stage)
        .into_iter()
        .find(|(_, slot)| first_node_by_class(slot, "card-selected").is_some())
        .unwrap();
    let selected = first_node_by_class(slot, "card-selected").unwrap();
    let centre = left + slot.layout.width / 2.0;
    assert!(
        (centre - (stage.layout.x + stage.layout.width / 2.0)).abs() < 1.0,
        "selected card is centred: {centre} in {:?}",
        stage.layout
    );
    assert!(card_label(selected).contains("w00"));
    assert!(
        stage.layout.width < 7.0 * 240.0 + 120.0,
        "the stage holds the cards, not the output width: {:?}",
        stage.layout
    );
    // The stage clips to the visible cards; the buffer cards wait wholly
    // outside it.
    let mut slots: Vec<_> = parallax_slots(&stage).into_iter().map(|(left, _)| left).collect();
    slots.sort_by(f32::total_cmp);
    let (start, end) = (stage.layout.x, stage.layout.x + stage.layout.width);
    assert!(slots[0] + 220.0 <= start && slots[6] >= end, "{slots:?} in {:?}", stage.layout);
    assert!(slots[1] >= start && slots[5] + 220.0 <= end, "{slots:?} in {:?}", stage.layout);

    // Equal slanted cards whose pictures are slanted back upright and pan
    // against the card's distance from the centre.
    let skew = stage.computed_style.transform.skew_x;
    assert!(skew < 0.0, "the strip is slanted: {skew}");
    let pans: Vec<f32> = cards
        .iter()
        .map(|card| {
            assert_eq!(card.computed_style.transform.skew_x, 0.0);
            let picture = first_node_by_class(card, "panorama").unwrap();
            let picture = picture.computed_style.transform;
            assert!((picture.skew_x + skew).abs() < 1e-5, "picture is upright");
            picture.translate_x
        })
        .collect();
    assert_eq!(pans[3], 0.0);
    let scales: Vec<f32> = cards
        .iter()
        .map(|card| card.computed_style.transform.scale_x)
        .collect();
    assert!(
        scales[3] > 1.0 && scales.iter().enumerate().all(|(i, s)| i == 3 || *s == 1.0),
        "only the centred card is enlarged: {scales:?}"
    );
    assert!(pans[1] > pans[2] && pans[2] > 0.0, "{pans:?}");
    assert!(pans[5] < pans[4] && pans[4] < 0.0, "{pans:?}");
    assert!(
        component.child_surface_requests().is_empty(),
        "off-stage buffer cards stay on the surface"
    );

    // Stepping slides the next card's node into the centre.
    let next = cards[4].mesh_key().unwrap().to_owned();
    let key = |component: &mut FrontendSurfaceComponent, name: &str| {
        let requests = component
            .handle_input(
                &theme(),
                width,
                height,
                ComponentInput::KeyPressed {
                    key: name.into(),
                    modifiers: Default::default(),
                },
            )
            .unwrap();
        paint(component, width, height);
        format!("{requests:?}")
    };
    key(&mut component, "ArrowRight");
    let (stage, _) = carousel_state(&component);
    let selected = first_node_by_class(&stage, "card-selected").unwrap();
    assert_eq!(selected.mesh_key(), Some(next.as_str()));
    assert!(!component.transitions.is_empty(), "the strip must animate");
    let grown = selected.computed_style.transform.scale_x;
    assert!(
        grown < 1.0 + (scales[3] - 1.0) / 2.0,
        "the new centre card grows over the transition, not at once: {grown}"
    );

    key(&mut component, "ArrowLeft");
    key(&mut component, "ArrowLeft");
    assert!(carousel_selection(&component).contains("w08"));
    // A page is the five visible cards.
    key(&mut component, "PageDown");
    assert!(carousel_selection(&component).contains("w04"));
    let requests = key(&mut component, "Enter");
    assert!(
        requests.contains("set_backdrop_image")
            && requests.contains("w04.png")
            && requests.contains("wallpaper-parallax"),
        "Enter applies and closes: {requests}"
    );
}

#[test]
fn parallax_strip_with_few_wallpapers_shows_each_once() {
    let mut component = host("wallpaper-parallax");
    update(&mut component, "mesh.wallpapers", sample_wallpapers(3));
    paint(&mut component, 1920, 1080);
    let (stage, _) = carousel_state(&component);
    let mut shown: Vec<String> = parallax_slots(&stage)
        .into_iter()
        .filter(|(left, _)| *left + 220.0 > stage.layout.x && *left < stage.layout.x + stage.layout.width)
        .map(|(_, slot)| card_label(first_node_by_class(slot, "card").unwrap()))
        .collect();
    shown.sort();
    shown.dedup();
    assert_eq!(shown.len(), 3, "{shown:?}");
    assert!(stage.layout.width < 3.0 * 240.0 + 60.0, "{:?}", stage.layout);
}

fn carousel_selection(component: &FrontendSurfaceComponent) -> String {
    let (stage, _) = carousel_state(component);
    card_label(first_node_by_class(&stage, "card-selected").unwrap())
}

/// Each visible card's left edge on the stage.
/// Each card slot with its left edge on the surface, before the stage's slant,
/// as currently drawn: its place on the strip moved by the strip's and its
/// own offsets.
fn parallax_slots(stage: &WidgetNode) -> Vec<(f32, &WidgetNode)> {
    let strip = first_node_by_class(stage, "strip").unwrap();
    strip
        .children
        .iter()
        .filter(|slot| slot.class_tokens().iter().any(|class| class == "slot"))
        .map(|slot| {
            let shift = strip.computed_style.transform.translate_x + slot.computed_style.transform.translate_x;
            (slot.layout.x + shift, slot)
        })
        .collect()
}

/// Each card's left edge on the stage.
fn parallax_card_edges(component: &FrontendSurfaceComponent) -> Vec<f32> {
    let stage = first_node_by_class(component.last_tree.as_ref().unwrap(), "stage").unwrap();
    let mut edges: Vec<f32> =
        parallax_slots(stage).into_iter().map(|(left, _)| left - stage.layout.x).collect();
    edges.sort_by(f32::total_cmp);
    edges
}

#[test]
fn parallax_strip_keeps_both_sides_filled_while_scrolling_fast() {
    // Each card used to slide on its own and leave the strip as soon as its
    // place did; a burst of wheel notches restarted every slide, so the strip
    // bunched to one side and left the other empty. Showing the cards beyond
    // the visible ones while browsing then filled it, but also showed them
    // past both ends of the strip, and cards added mid-burst still overlapped
    // their lagging neighbours.
    let mut component = host("wallpaper-parallax");
    update(&mut component, "mesh.wallpapers", sample_wallpapers(12));
    let (width, height) = (2880, 900);
    let theme = theme();
    let extent = SurfaceExtent::unpadded(width, height);
    let mut pixels = PixelBuffer::new(width, height);
    let frame = |component: &mut FrontendSurfaceComponent, pixels: &mut PixelBuffer| {
        component.tick().unwrap();
        component
            .paint_raster(&theme, extent, pixels, 1.0)
            .unwrap();
        std::thread::sleep(Duration::from_millis(16));
    };
    for _ in 0..20 {
        frame(&mut component, &mut pixels);
    }
    let stage = first_node_by_class(component.last_tree.as_ref().unwrap(), "stage")
        .unwrap()
        .layout;
    let slant = 12f32.to_radians().tan();
    let mid = stage.y + stage.height / 2.0;
    // Painted pixels in the stage's rows that lie `from`..`to` from the
    // slanted stage's left edge on that row.
    let zone = |pixels: &PixelBuffer, from: f32, to: f32| {
        let mut painted = 0;
        for y in (stage.y as u32..(stage.y + stage.height) as u32).step_by(4) {
            let edge = stage.x - (y as f32 - mid) * slant;
            let first = (edge + from).clamp(0.0, width as f32) as u32;
            let last = (edge + to).clamp(0.0, width as f32) as u32;
            for x in (first..last).step_by(2) {
                if pixels.data()[((y * width + x) * 4 + 3) as usize] > 8 {
                    painted += 1;
                }
            }
        }
        painted
    };
    let outside = |pixels: &PixelBuffer| {
        zone(pixels, -400.0, -2.0) + zone(pixels, stage.width + 2.0, stage.width + 400.0)
    };
    let inside = |edges: Vec<f32>| -> Vec<f32> {
        edges.into_iter().filter(|x| *x + 220.0 > 0.0 && *x < stage.width).collect()
    };
    let rest = inside(parallax_card_edges(&component));
    assert_eq!(rest.len(), 5, "{rest:?}");
    let pitch = rest[1] - rest[0];
    for step in 0..90 {
        if step < 24 && step % 3 == 0 {
            component
                .call_namespaced_handler(
                    "onScroll",
                    &[serde_json::json!({"type": "scroll", "delta": {"x": 0, "y": 1}})],
                )
                .unwrap();
        }
        frame(&mut component, &mut pixels);
        if (3..24).contains(&step) {
            let edges = inside(parallax_card_edges(&component));
            let widest = edges.windows(2).map(|pair| pair[1] - pair[0]).fold(0.0, f32::max);
            assert!(edges.len() >= 5, "step {step}: {edges:?}");
            assert!(widest < pitch * 1.6, "step {step}: a gap in {edges:?}");
            // The cards move together: only the centre card's growth changes
            // their spacing.
            for pair in edges.windows(2) {
                let spacing = pair[1] - pair[0];
                assert!((spacing - pitch).abs() <= 34.0, "step {step}: cards bunch up in {edges:?}");
            }
            assert!(edges[0] < stage.width * 0.2, "step {step}: left side empty {edges:?}");
            assert!(edges[edges.len() - 1] > stage.width * 0.6, "step {step}: right side empty {edges:?}");
            assert_eq!(outside(&pixels), 0, "step {step}: a card shows past the strip's ends");
        }
    }
    assert_eq!(inside(parallax_card_edges(&component)), rest, "the strip settles centred again");
    // At rest nothing is left between the outer visible cards and the
    // strip's ends, nor past them.
    assert_eq!(zone(&pixels, rest[4] + 222.0, stage.width + 400.0), 0, "stale card at the right edge");
    assert_eq!(zone(&pixels, -400.0, rest[0] - 2.0), 0, "stale card at the left edge");
    assert!(zone(&pixels, rest[2], rest[2] + 200.0) > 500, "the cards are drawn");
}

#[test]
fn wallpaper_carousel_is_a_top_widget_driven_by_the_keyboard() {
    let (width, height) = (1920, 1080);
    let mut component = host("wallpaper-carousel");
    let wallpapers: Vec<_> = (0..12)
        .map(|index| {
            serde_json::json!({
                "path": format!("/walls/w{index:02}.png"),
                "name": format!("w{index:02}"),
                "thumbnail": "",
                "panorama": "",
                "color": "",
            })
        })
        .collect();
    update(
        &mut component,
        "mesh.wallpapers",
        serde_json::json!({"available": true, "directory": "/walls", "wallpapers": wallpapers}),
    );
    paint(&mut component, width, height);

    // Content-sized rather than a full-screen overlay; layer-shell anchors
    // it to the top edge, so it fits the upper half of a 1080p output.
    let root = component.last_tree.as_ref().unwrap();
    let widget = first_node_by_class(root, "widget").unwrap().layout;
    assert!(
        widget.width < width as f32 && widget.height < height as f32 / 2.0,
        "widget is content-sized: {widget:?}"
    );

    // Surface keybinds reach the strip with nothing focused.
    let key = |component: &mut FrontendSurfaceComponent, name: &str| {
        component
            .handle_input(
                &theme(),
                width,
                height,
                ComponentInput::KeyPressed {
                    key: name.into(),
                    modifiers: Default::default(),
                },
            )
            .unwrap();
        paint(component, width, height);
    };
    key(&mut component, "ArrowRight");
    key(&mut component, "ArrowRight");
    assert!(carousel_selection(&component).contains("w02"));
    key(&mut component, "ArrowLeft");
    key(&mut component, "ArrowLeft");
    key(&mut component, "ArrowLeft");
    assert!(carousel_selection(&component).contains("w11"));
    // A page is the seven visible cards.
    key(&mut component, "PageDown");
    assert!(carousel_selection(&component).contains("w06"));
    key(&mut component, "PageUp");
    assert!(carousel_selection(&component).contains("w11"));

    // Enter and Space both apply the centred wallpaper and close the widget.
    for submit in ["Enter", "Space"] {
        let requests = component
            .handle_input(
                &theme(),
                width,
                height,
                ComponentInput::KeyPressed {
                    key: submit.into(),
                    modifiers: Default::default(),
                },
            )
            .unwrap();
        let requests = format!("{requests:?}");
        assert!(
            requests.contains("set_backdrop_image") && requests.contains("w11.png"),
            "{submit} applies: {requests}"
        );
        assert!(
            requests.contains("wallpaper-carousel"),
            "{submit} closes: {requests}"
        );
    }
    let requests = component
        .handle_input(
            &theme(),
            width,
            height,
            ComponentInput::KeyPressed {
                key: "Escape".into(),
                modifiers: Default::default(),
            },
        )
        .unwrap();
    let requests = format!("{requests:?}");
    assert!(
        requests.contains("wallpaper-carousel") && !requests.contains("set_backdrop_image"),
        "Escape only closes: {requests}"
    );
}

/// The default board's widget slots in paint order.
fn widget_slots(tree: &WidgetNode) -> Vec<&WidgetNode> {
    fn walk<'a>(node: &'a WidgetNode, out: &mut Vec<&'a WidgetNode>) {
        if node
            .attributes
            .get_by_name("class")
            .is_some_and(|class| class.split_whitespace().any(|class| class == "widget-slot"))
        {
            out.push(node);
        }
        node.children.iter().for_each(|child| walk(child, out));
    }
    let mut out = Vec::new();
    walk(tree, &mut out);
    out
}

/// `onResize` arguments for a finished resize of one board widget.
fn resize_args(id: &str, width: u32, height: u32) -> [serde_json::Value; 4] {
    [
        serde_json::json!(id),
        serde_json::json!(width),
        serde_json::json!(height),
        serde_json::json!(true),
    ]
}

/// One widget record of the board's `widgets` list.
fn board_widget(component: &FrontendSurfaceComponent, id: &str) -> serde_json::Value {
    component
        .runtime_state(component.root_instance_key())
        .unwrap()
        .get_ref("widgets")
        .and_then(|widgets| widgets.as_array())
        .and_then(|widgets| widgets.iter().find(|widget| widget["id"] == id))
        .cloned()
        .unwrap_or_else(|| panic!("board has no {id}"))
}

#[test]
fn liquid_glass_desktop_cards_fit_laptop_and_large_outputs() {
    for width in [640, 800, 960, 1200, 1440, 1920, 2880] {
        let mut component = GlassCatalog::new().mount_instance(
            "glass-widgets",
            &format!("@mesh/glass-widgets#fit-{width}-{}", std::process::id()),
        );
        update(
            &mut component,
            "mesh.weather",
            serde_json::json!({"available":true,"location":"Bratislava","temperature":17,"feels_like":16,"unit":"C","condition":"cloudy","is_day":true,"hourly":[
                {"time":1800000000,"temperature":18,"condition":"clear"},
                {"time":1800003600,"temperature":19,"condition":"cloudy"},
                {"time":1800007200,"temperature":17,"condition":"rain"},
                {"time":1800010800,"temperature":16,"condition":"rain"}
            ]}),
        );
        paint(&mut component, width, 1000);
        if width == 1920 {
            preview(&mut component, width, 1000, "widgets");
        }
        let tree = component.last_tree.as_ref().unwrap();
        let slots = widget_slots(tree);
        let (media, weather) = (slots[0], slots[1]);
        for card in [media, weather] {
            assert!(card.layout.x >= 0.0);
            assert!(
                card.layout.x + card.layout.width <= width as f32 + 1.0,
                "{width}: {:?}",
                card.layout
            );
        }
        let media_card = first_node_by_class(tree, "media-card").unwrap();
        let weather_card = first_node_by_class(tree, "weather-card").unwrap();
        assert_eq!(
            media_card.layout.width,
            if width <= 800 { 360.0 } else { 480.0 },
            "{width}: slot={:?}, root={:?}",
            media.layout,
            tree.layout
        );
        assert_eq!(
            weather_card.layout.width,
            if width <= 800 { 360.0 } else { 384.0 }
        );
        if width <= 960 {
            assert!(weather.layout.y >= media.layout.y + media.layout.height);
        } else {
            assert!(weather.layout.x >= media.layout.x + media.layout.width);
        }
        let texts = rendered_text(&component);
        assert!(texts.iter().any(|text| text == "Bratislava"), "{texts:?}");
    }
}

#[test]
fn liquid_glass_desktop_cards_resize_live_independently_and_reset() {
    fn frame(component: &mut FrontendSurfaceComponent, width: u32, height: u32) {
        paint(component, width, height);
        if component.wants_immediate_rerender() {
            paint(component, width, height);
        }
        assert!(
            !component
                .display_list_paint_commands()
                .iter()
                .any(|command| {
                    command.kind == mesh_core_render::DisplayPaintCommandKind::Scrollbars
                }),
            "resize controls and cards must not introduce overlapping scrollbars"
        );
    }
    let mut component = GlassCatalog::new().mount_instance(
        "glass-widgets",
        &format!("@mesh/glass-widgets#resize-{}", std::process::id()),
    );
    Arc::make_mut(&mut component.settings)
        .set_namespace("shell", serde_json::json!({"motion":{"reduced":true}}));
    component.motion_policy.reduced_motion = true;
    frame(&mut component, 1920, 1000);
    let instance_key = component.root_instance_key().to_owned();
    let handler = |name: &str| format!("__mesh_embed__::{instance_key}::{name}");
    for (id, width, height) in [("media-1", 600, 280), ("weather-1", 440, 340)] {
        component
            .call_namespaced_handler(&handler("onResize"), &resize_args(id, width, height))
            .unwrap();
        frame(&mut component, 1920, 1000);
    }
    let tree = component.last_tree.as_ref().unwrap();
    let media = first_node_by_class(tree, "media-card").unwrap();
    let weather = first_node_by_class(tree, "weather-card").unwrap();
    assert_eq!((media.layout.width, media.layout.height), (600.0, 280.0));
    assert_eq!(
        (weather.layout.width, weather.layout.height),
        (440.0, 340.0)
    );
    assert_eq!(
        first_node_by_class(tree, "spectrum-strip")
            .unwrap()
            .layout
            .width,
        600.0
    );
    component.reload_source().unwrap();
    frame(&mut component, 1920, 1000);
    let tree = component.last_tree.as_ref().unwrap();
    assert_eq!(
        first_node_by_class(tree, "media-card")
            .unwrap()
            .layout
            .width,
        600.0
    );
    assert_eq!(
        first_node_by_class(tree, "weather-card")
            .unwrap()
            .layout
            .height,
        340.0
    );
    for width in [640, 960, 1200] {
        let mut small = GlassCatalog::new().mount_instance(
            "glass-widgets",
            &format!("@mesh/glass-widgets#resize-{width}-{}", std::process::id()),
        );
        frame(&mut small, width, 1000);
        let key = small.root_instance_key().to_owned();
        for (id, width, height) in [("media-1", 600, 186), ("weather-1", 440, 268)] {
            small
                .call_namespaced_handler(
                    &format!("__mesh_embed__::{key}::onResize"),
                    &resize_args(id, width, height),
                )
                .unwrap();
        }
        frame(&mut small, width, 1000);
        let tree = small.last_tree.as_ref().unwrap();
        for class in ["media-card", "weather-card"] {
            let card = first_node_by_class(tree, class).unwrap();
            assert!(
                card.layout.x >= 0.0 && card.layout.x + card.layout.width <= width as f32 + 1.0,
                "{width}: {class}: {:?}",
                card.layout
            );
        }
    }
    component
        .call_namespaced_handler(&handler("onResize"), &resize_args("media-1", 1, 280))
        .unwrap();
    component
        .call_namespaced_handler(&handler("onResize"), &resize_args("weather-1", 440, 10000))
        .unwrap();
    frame(&mut component, 1920, 1000);
    let tree = component.last_tree.as_ref().unwrap();
    assert_eq!(
        first_node_by_class(tree, "media-card")
            .unwrap()
            .layout
            .width,
        360.0
    );
    assert_eq!(
        first_node_by_class(tree, "weather-card")
            .unwrap()
            .layout
            .height,
        480.0
    );
    for id in ["media-1", "weather-1"] {
        component
            .call_namespaced_handler(
                &handler("onPreset"),
                &[serde_json::json!(id), serde_json::json!("medium")],
            )
            .unwrap();
    }
    frame(&mut component, 1920, 1000);
    let tree = component.last_tree.as_ref().unwrap();
    let media = first_node_by_class(tree, "media-card").unwrap();
    let weather = first_node_by_class(tree, "weather-card").unwrap();
    assert_eq!((media.layout.width, media.layout.height), (480.0, 186.0));
    assert_eq!(
        (weather.layout.width, weather.layout.height),
        (384.0, 268.0)
    );

    press(&mut component, "editToggle", 1920, 1000);
    frame(&mut component, 1920, 1000);
    assert!(component.child_surface_requests().is_empty());
    let tree = component.last_tree.as_ref().unwrap();
    let handle = first_node_with_ref(tree, "resizeHandle").expect("resize mode exposes a handle");
    let (left, top, right, bottom) =
        find_node_bounds_by_key(tree, handle.mesh_key().unwrap(), 0.0, 0.0).unwrap();
    let (x, y) = ((left + right) / 2.0, (top + bottom) / 2.0);
    for input in [
        ComponentInput::PointerButton {
            x,
            y,
            button: 0x110,
            pressed: true,
        },
        ComponentInput::PointerMove {
            x: x + 80.0,
            y: y + 40.0,
        },
    ] {
        component.handle_input(&theme(), 1920, 1000, input).unwrap();
        frame(&mut component, 1920, 1000);
    }
    let tree = component.last_tree.as_ref().unwrap();
    let card = first_node_by_class(tree, "media-card").unwrap();
    let dragged_width = card.layout.width;
    assert_eq!(card.layout.height, 226.0);
    let handle = first_node_with_ref(tree, "resizeHandle").unwrap();
    let (left, _, right, _) =
        find_node_bounds_by_key(tree, handle.mesh_key().unwrap(), 0.0, 0.0).unwrap();
    assert!(((left + right) / 2.0 - (x + 80.0)).abs() < 5.0);
    assert_eq!(
        first_node_by_class(tree, "widget-card")
            .unwrap()
            .layout
            .height,
        226.0
    );
    component
        .handle_input(
            &theme(),
            1920,
            1000,
            ComponentInput::PointerButton {
                x: x + 80.0,
                y: y + 40.0,
                button: 0x110,
                pressed: false,
            },
        )
        .unwrap();
    component
        .handle_input(
            &theme(),
            1920,
            1000,
            ComponentInput::KeyPressed {
                key: "ArrowRight".into(),
                modifiers: Default::default(),
            },
        )
        .unwrap();
    frame(&mut component, 1920, 1000);
    let card = first_node_by_class(component.last_tree.as_ref().unwrap(), "media-card").unwrap();
    assert!((card.layout.width - (dragged_width + 10.0)).abs() < 5.0);
    assert_eq!(card.layout.height, 226.0);
    component
        .handle_input(
            &theme(),
            1920,
            1000,
            ComponentInput::KeyPressed {
                key: "Escape".into(),
                modifiers: Default::default(),
            },
        )
        .unwrap();
    frame(&mut component, 1920, 1000);
    assert!(first_node_with_ref(component.last_tree.as_ref().unwrap(), "resizeHandle").is_none());
}

/// The Aero reflection-band idiom: a positioned mid stop through a theme
/// token must resolve, lower to the new gradient paint, and raster as a
/// crisp band rather than an evenly spaced blend.
#[test]
fn desktop_theme_positioned_gradient_paints_a_reflection_band() {
    let pack = shipped_theme_file("liquid-glass", "theme.css");
    let mut overrides = HashMap::new();
    overrides.insert(
        "glass.surface.dock".to_string(),
        mesh_core_theme::TokenValue::String(
            "linear-gradient(to bottom, #ffffff00, #ffffff00 40%, #ffffffff 40%, #ffffffff 45%, #ffffff00 45%)"
                .to_string(),
        ),
    );
    let mut layers = vec![ThemeModuleLayer {
        module_id: "@mesh/glass-material".into(),
        module: ThemeModule {
            tokens: overrides,
            ..Default::default()
        },
        families: Vec::new(),
    }];
    // The dock's own surface token beats the family share: compose gives the
    // module layer the last word before the pack merges its @module block.
    let mut dock_tokens = HashMap::new();
    dock_tokens.insert(
        "glass.surface.dock".to_string(),
        mesh_core_theme::TokenValue::String(
            "linear-gradient(to bottom, #ffffff00, #ffffff00 40%, #ffffffff 40%, #ffffffff 45%, #ffffff00 45%)"
                .to_string(),
        ),
    );
    layers.push(ThemeModuleLayer {
        module_id: "@mesh/glass-dock".into(),
        module: ThemeModule {
            tokens: dock_tokens,
            ..Default::default()
        },
        families: vec!["@mesh/glass-material".into()],
    });
    for module in ["glass-bar"] {
        layers.push(ThemeModuleLayer {
            module_id: format!("@mesh/{module}"),
            module: ThemeModule::default(),
            families: vec!["@mesh/glass-material".into()],
        });
    }
    let themed = Theme::compose_layers(
        &default_theme(),
        &pack,
        "@mesh/liquid-glass",
        "dark",
        layers,
        &HashMap::new(),
    )
    .unwrap();
    let mut component = GlassCatalog::new().mount_instance(
        "glass-dock",
        &format!("@mesh/glass-dock#gradient-{}", std::process::id()),
    );
    reduce_motion(&mut component);
    let mut pixels = PixelBuffer::new(1920, 180);
    let clock = mesh_core_scripting::clock::ManualClock::hold();
    component
        .paint_raster(
            &themed,
            SurfaceExtent::unpadded(1920, 180),
            &mut pixels,
            1.0,
        )
        .unwrap();
    clock.advance(Duration::from_secs(1));
    pixels.clear(mesh_core_elements::style::Color::TRANSPARENT);
    component
        .paint_raster(
            &themed,
            SurfaceExtent::unpadded(1920, 180),
            &mut pixels,
            1.0,
        )
        .unwrap();
    let tree = component.last_tree.as_ref().unwrap();
    let dock_node = first_node_by_class(tree, "dock").expect("dock shelf");
    assert!(
        matches!(
            &dock_node.computed_style.background_paint,
            mesh_core_elements::style::BackgroundPaint::Gradient(_)
        ),
        "{:?}",
        dock_node.computed_style.background_paint
    );
    let dock = dock_node.layout;
    // Probe inside the shelf's end padding, clear of its rounded corners and
    // of the launcher tiles.
    let x = (dock.x + 14.0) as u32;
    let at = |fraction: f32| ((dock.y + dock.height * fraction) as u32).min(179);
    let mid = pixels.get_pixel(x, at(0.425));
    assert!(mid.a > 200, "band must be near-opaque: {mid:?}");
    let above = pixels.get_pixel(x, at(0.3));
    let below = pixels.get_pixel(x, at(0.55));
    assert!(
        mid.a > above.a + 100 && mid.a > below.a + 100,
        "the band is positioned, not evenly spaced: {mid:?} vs {above:?}/{below:?}"
    );
}

#[test]
fn desktop_widgets_export_real_blur_and_do_not_draw_scrollbars() {
    let clock = mesh_core_scripting::clock::ManualClock::hold();
    let mut component = GlassCatalog::new().mount_instance(
        "glass-widgets",
        &format!("@mesh/glass-widgets#blur-{}", std::process::id()),
    );
    component.motion_policy.reduced_motion = true;
    for (width, height) in [(1920, 1000), (640, 1000)] {
        paint(&mut component, width, height);
        clock.advance(Duration::from_secs(1));
        paint(&mut component, width, height);
        assert!(!component.display_list_blur_regions().is_empty());
        assert!(!component
            .display_list_paint_commands()
            .iter()
            .any(|command| matches!(
                command.kind,
                mesh_core_render::display_list::DisplayPaintCommandKind::ApplyBackdropRefraction
                    | mesh_core_render::display_list::DisplayPaintCommandKind::Scrollbars
            )));
    }
}

#[test]
fn desktop_media_tracks_playback_position_and_direction() {
    let mut component = GlassCatalog::new().mount_instance(
        "glass-widgets",
        &format!("@mesh/glass-widgets#playback-{}", std::process::id()),
    );
    component.motion_policy.reduced_motion = true;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let mut payload = serde_json::json!({
        "available":true,"playback_state":"playing","player":"test","title":"First","artist":"Artist",
        "album":"Album","art_path":"","position":42,"length":215,"updated_at":now,
    });
    update(&mut component, "mesh.media", payload.clone());
    paint(&mut component, 1920, 1000);
    let tree = component.last_tree.as_ref().unwrap();
    assert!(rendered_text(&component).contains(&"First".into()));
    let glyph = first_node_by_class(tree, "media-ctl-glyph-main").unwrap();
    assert_eq!(
        glyph
            .attributes
            .get(mesh_core_elements::Prop::Name)
            .map(String::as_str),
        Some("media-playback-pause")
    );
    let seek = first_node_by_class(tree, "media-seek").unwrap();
    let initial = seek
        .attributes
        .get(mesh_core_elements::Prop::Value)
        .unwrap()
        .parse::<f64>()
        .unwrap();
    assert!((42.0..=43.0).contains(&initial), "{initial}");
    std::thread::sleep(Duration::from_millis(1100));
    component
        .run_due_script_tasks(std::time::Instant::now())
        .unwrap();
    paint(&mut component, 1920, 1000);
    let progressed = first_node_by_class(component.last_tree.as_ref().unwrap(), "media-seek")
        .unwrap()
        .attributes
        .get(mesh_core_elements::Prop::Value)
        .unwrap()
        .parse::<f64>()
        .unwrap();
    assert!(
        progressed >= 43.0,
        "timer must advance playback: {progressed}"
    );
    payload["playback_state"] = serde_json::json!("paused");
    payload["position"] = serde_json::json!(73);
    update(&mut component, "mesh.media", payload.clone());
    paint(&mut component, 1920, 1000);
    let tree = component.last_tree.as_ref().unwrap();
    assert_eq!(
        first_node_by_class(tree, "media-ctl-glyph-main")
            .unwrap()
            .attributes
            .get(mesh_core_elements::Prop::Name)
            .map(String::as_str),
        Some("media-playback-start")
    );
    assert!(rendered_text(&component).contains(&"01:13".into()));
    let previous = first_node_by_class(tree, "media-ctl")
        .unwrap()
        .mesh_key()
        .unwrap()
        .to_owned();
    component.focused_key = Some(previous);
    component
        .handle_input(
            &theme(),
            1920,
            1000,
            ComponentInput::KeyPressed {
                key: "Enter".into(),
                modifiers: Default::default(),
            },
        )
        .unwrap();
    payload["title"] = serde_json::json!("Previous");
    payload["position"] = serde_json::json!(0);
    update(&mut component, "mesh.media", payload.clone());
    paint(&mut component, 1920, 1000);
    let tree = component.last_tree.as_ref().unwrap();
    assert!(first_node_by_class(tree, "track-previous-b").is_some());
    payload["title"] = serde_json::json!("External next");
    payload["playback_state"] = serde_json::json!("playing");
    update(&mut component, "mesh.media", payload);
    paint(&mut component, 1920, 1000);
    assert!(first_node_by_class(component.last_tree.as_ref().unwrap(), "track-next-a").is_some());
    for (active, level) in [(true, 1.0), (true, 0.25), (false, 0.0)] {
        update(
            &mut component,
            "mesh.visualizer",
            serde_json::json!({"available":true,"active":active,"bars":vec![level;24]}),
        );
        paint(&mut component, 1920, 1000);
        let tree = component.last_tree.as_ref().unwrap();
        let bars = first_node_by_class(tree, "spectrum-bars").unwrap();
        let geometry = mesh_core_elements::ShapeGeometry::from_node(bars);
        if active {
            let geometry = geometry.expect("active spectrum draws bars");
            let mesh_core_elements::ShapeKind::Bars { values, .. } = geometry.kind() else {
                panic!("spectrum is a bars shape");
            };
            assert_eq!(values.len(), 24);
            assert!(
                values.iter().all(|value| (value - level as f32).abs() < 0.00001),
                "spectrum should reflect latest sample: {values:?}"
            );
        } else {
            assert!(geometry.is_none(), "an idle spectrum draws no bars");
        }
        assert_eq!(
            first_node_by_class(tree, "spectrum-idle").is_some(),
            !active
        );
    }
    preview(&mut component, 1920, 1000, "widgets-playback");
}

#[test]
fn desktop_widgets_resize_during_playback_without_forced_rebuilds() {
    let mut component = GlassCatalog::new().mount_instance(
        "glass-widgets",
        &format!("@mesh/glass-widgets#live-resize-{}", std::process::id()),
    );
    let mut media = serde_json::json!({"available":true,"playback_state":"playing","player":"test","title":"Track","artist":"Artist","position":10,"length":200,"updated_at":0});
    update(&mut component, "mesh.media", media.clone());
    paint(&mut component, 1920, 1000);
    press(&mut component, "editToggle", 1920, 1000);
    let tree = component.last_tree.as_ref().unwrap();
    let handle = first_node_with_ref(tree, "resizeHandle").unwrap();
    let (left, top, right, bottom) =
        find_node_bounds_by_key(tree, handle.mesh_key().unwrap(), 0.0, 0.0).unwrap();
    let (x, y) = ((left + right) / 2.0, (top + bottom) / 2.0);
    component
        .handle_input(
            &theme(),
            1920,
            1000,
            ComponentInput::PointerButton {
                x,
                y,
                button: 0x110,
                pressed: true,
            },
        )
        .unwrap();
    for delta in [20.0, 40.0, 80.0, 120.0] {
        component
            .handle_input(
                &theme(),
                1920,
                1000,
                ComponentInput::PointerMove {
                    x: x + delta,
                    y: y + delta,
                },
            )
            .unwrap();
        media["position"] = serde_json::json!(10.0 + delta / 20.0);
        update(&mut component, "mesh.media", media.clone());
        update(
            &mut component,
            "mesh.visualizer",
            serde_json::json!({"available":true,"active":true,"bars":vec![0.5;24]}),
        );
        update(
            &mut component,
            "mesh.weather",
            serde_json::json!({"available":true,"location":"Bratislava","temperature":delta,"feels_like":delta,"unit":"C","condition":"clear","is_day":true,"hourly":[]}),
        );
        for _ in 0..3 {
            paint(&mut component, 1920, 1000);
            let tree = component.last_tree.as_ref().unwrap();
            let handle = first_node_with_ref(tree, "resizeHandle").unwrap();
            let (l, _, r, _) =
                find_node_bounds_by_key(tree, handle.mesh_key().unwrap(), 0.0, 0.0).unwrap();
            assert!(
                ((l + r) / 2.0 - (x + delta)).abs() < 5.0,
                "handle must follow pointer at delta {delta}"
            );
            let card = first_node_by_class(tree, "media-card").unwrap();
            let weather = first_node_by_class(tree, "weather-card").unwrap();
            assert_eq!(
                (weather.layout.width, weather.layout.height),
                (384.0, 268.0),
                "a weather update must preserve its responsive default dimensions"
            );

            let media = board_widget(&component, "media-1");
            assert_eq!(
                (card.layout.width, card.layout.height),
                (
                    media["width"].as_f64().unwrap() as f32,
                    186.0 + delta
                ),
                "delta={delta}; widget={media:?}; child={:?}; style={:?}",
                card.template_bindings()
                    .and_then(|bindings| component.runtime_state(&bindings.instance_key))
                    .map(|state| state.get_ref("props").cloned()),
                card.attributes.get(mesh_core_elements::Prop::Style)
            );
            let drawn = component
                .display_list_paint_commands()
                .iter()
                .find(|command| {
                    command.node.id == card.id
                        && command.kind == mesh_core_render::DisplayPaintCommandKind::Node
                })
                .unwrap();
            let expected_width = card.layout.width * card.computed_style.transform.scale_x;
            let expected_height = card.layout.height * card.computed_style.transform.scale_y;
            assert!(
                (drawn.node.layout.width - expected_width).abs() < 0.01
                    && (drawn.node.layout.height - expected_height).abs() < 0.01,
                "paint command must resize with the card: {:?}",
                drawn.node.layout
            );
        }
    }
}

#[test]
fn desktop_track_changes_resolve_and_run_component_keyframes() {
    let mut component = GlassCatalog::new().mount_instance(
        "glass-widgets",
        &format!("@mesh/glass-widgets#motion-{}", std::process::id()),
    );
    let mut media = serde_json::json!({"available":true,"playback_state":"playing","player":"test","title":"First","artist":"Artist","position":10,"length":200,"updated_at":0});
    update(&mut component, "mesh.media", media.clone());
    paint(&mut component, 1920, 1000);
    media["title"] = serde_json::json!("Second");
    update(&mut component, "mesh.media", media.clone());
    paint(&mut component, 1920, 1000);
    let body = first_node_by_class(component.last_tree.as_ref().unwrap(), "media-body").unwrap();
    assert!(
        component
            .keyframe_animation_slots
            .keys()
            .any(|(id, _)| *id == body.id),
        "track body must have a resolved animation, not just an animation class"
    );
    assert!(
        body.computed_style.transform.translate_x > 1.0,
        "new next track must enter from the right"
    );
    assert_eq!(body.computed_style.animations[0].duration_ms, 240);
    press(&mut component, "previousTrack", 1920, 1000);
    media["title"] = serde_json::json!("Previous");
    update(&mut component, "mesh.media", media.clone());
    paint(&mut component, 1920, 1000);
    let body = first_node_by_class(component.last_tree.as_ref().unwrap(), "media-body").unwrap();
    assert!(
        body.computed_style.transform.translate_x < -1.0,
        "previous track must enter from the left"
    );
    press(&mut component, "nextTrack", 1920, 1000);
    media["title"] = serde_json::json!("Next again");
    update(&mut component, "mesh.media", media);
    paint(&mut component, 1920, 1000);
    assert!(
        first_node_by_class(component.last_tree.as_ref().unwrap(), "media-body")
            .unwrap()
            .computed_style
            .transform
            .translate_x
            > 1.0
    );
}

#[test]
fn desktop_seek_drag_keeps_preview_until_release_and_acknowledgement() {
    let mut component = GlassCatalog::new().mount_instance(
        "glass-widgets",
        &format!("@mesh/glass-widgets#seek-{}", std::process::id()),
    );
    Arc::make_mut(&mut component.settings)
        .set_namespace("shell", serde_json::json!({"motion":{"reduced":true}}));
    let mut media = serde_json::json!({"available":true,"playback_state":"paused","player":"test","title":"Track","artist":"Artist","position":10,"length":200,"updated_at":0});
    update(&mut component, "mesh.media", media.clone());
    paint(&mut component, 1920, 1000);
    let tree = component.last_tree.as_ref().unwrap();
    let slider = first_node_by_class(tree, "media-seek").unwrap();
    let (left, top, right, bottom) =
        find_node_bounds_by_key(tree, slider.mesh_key().unwrap(), 0.0, 0.0).unwrap();
    let y = (top + bottom) / 2.0;
    let value = |component: &FrontendSurfaceComponent| {
        first_node_by_class(component.last_tree.as_ref().unwrap(), "media-seek")
            .unwrap()
            .attributes
            .get(mesh_core_elements::Prop::Value)
            .unwrap()
            .parse::<f64>()
            .unwrap()
    };
    let requests = component
        .handle_input(
            &theme(),
            1920,
            1000,
            ComponentInput::PointerButton {
                x: left + (right - left) * 0.4,
                y,
                button: 0x110,
                pressed: true,
            },
        )
        .unwrap();
    assert!(
        requests.is_empty(),
        "pointer seeking commits only at release: {requests:?}"
    );
    paint(&mut component, 1920, 1000);
    assert!((value(&component) - 80.0).abs() < 0.1);
    media["position"] = serde_json::json!(12);
    update(&mut component, "mesh.media", media.clone());
    paint(&mut component, 1920, 1000);
    assert!(
        (value(&component) - 80.0).abs() < 0.1,
        "incoming samples must not move a captured thumb"
    );
    let x = left + (right - left) * 0.7;
    let requests = component
        .handle_input(&theme(), 1920, 1000, ComponentInput::PointerMove { x, y })
        .unwrap();
    assert!(requests.is_empty());
    paint(&mut component, 1920, 1000);
    assert!((value(&component) - 140.0).abs() < 0.1);
    let requests = component
        .handle_input(
            &theme(),
            1920,
            1000,
            ComponentInput::PointerButton {
                x,
                y,
                button: 0x110,
                pressed: false,
            },
        )
        .unwrap();
    assert!(
        format!("{requests:?}").contains("seek"),
        "release sends the seek: {requests:?}"
    );
    update(&mut component, "mesh.media", media.clone());
    paint(&mut component, 1920, 1000);
    assert!(
        (value(&component) - 140.0).abs() < 0.1,
        "stale samples must not overwrite a pending seek"
    );
    for position in [140, 141] {
        media["position"] = serde_json::json!(position);
        update(&mut component, "mesh.media", media.clone());
        paint(&mut component, 1920, 1000);
        assert!(
            (value(&component) - position as f64).abs() < 0.1,
            "acknowledged playback resumes"
        );
    }
}

#[test]
fn desktop_seek_then_track_switch_resets_slider_and_elapsed_time() {
    for acknowledge in [false, true] {
        let mut component = GlassCatalog::new().mount_instance(
            "glass-widgets",
            &format!(
                "@mesh/glass-widgets#seek-switch-{acknowledge}-{}",
                std::process::id()
            ),
        );
        Arc::make_mut(&mut component.settings)
            .set_namespace("shell", serde_json::json!({"motion":{"reduced":true}}));
        let mut media = serde_json::json!({"available":true,"playback_state":"paused","player":"test","title":"First","artist":"Artist","album":"Album","position":0,"length":200,"updated_at":0});
        update(&mut component, "mesh.media", media.clone());
        paint(&mut component, 1920, 1000);
        let tree = component.last_tree.as_ref().unwrap();
        let slider = first_node_by_class(tree, "media-seek").unwrap();
        let (left, top, right, bottom) =
            find_node_bounds_by_key(tree, slider.mesh_key().unwrap(), 0.0, 0.0).unwrap();
        let (x, y) = (left + (right - left) * 0.685, (top + bottom) / 2.0);
        for pressed in [true, false] {
            component
                .handle_input(
                    &theme(),
                    1920,
                    1000,
                    ComponentInput::PointerButton {
                        x,
                        y,
                        button: 0x110,
                        pressed,
                    },
                )
                .unwrap();
            paint(&mut component, 1920, 1000);
        }
        if acknowledge {
            media["position"] = serde_json::json!(137);
            update(&mut component, "mesh.media", media.clone());
            paint(&mut component, 1920, 1000);
        }
        media["title"] = serde_json::json!("Mai");
        media["artist"] = serde_json::json!("Videoclub");
        media["position"] = serde_json::json!(0);
        media["length"] = serde_json::json!(218);
        update(&mut component, "mesh.media", media.clone());
        paint(&mut component, 1920, 1000);
        for position in [0, 1, 2] {
            media["position"] = serde_json::json!(position);
            update(&mut component, "mesh.media", media.clone());
            paint(&mut component, 1920, 1000);
            let tree = component.last_tree.as_ref().unwrap();
            let slider = first_node_by_class(tree, "media-seek").unwrap();
            let actual = slider
                .attributes
                .get(mesh_core_elements::Prop::Value)
                .unwrap()
                .parse::<f64>()
                .unwrap();
            assert!(
                (actual - position as f64).abs() < 0.1,
                "acknowledged={acknowledge}, new position={position}, slider={actual}, text={:?}",
                rendered_text(&component)
            );
            assert!(rendered_text(&component)
                .iter()
                .any(|text| text == &format!("00:{position:02}")));
        }
    }
}

fn preview(component: &mut FrontendSurfaceComponent, width: u32, height: u32, label: &str) {
    let Some(dir) = std::env::var_os("MESH_GLASS_PREVIEW_DIR") else {
        return;
    };
    let dir = PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(750));
    let pixels = paint(component, width, height);
    std::fs::write(
        dir.join(format!("{label}-tree.txt")),
        format!("{:#?}", component.last_tree),
    )
    .unwrap();
    std::fs::write(
        dir.join(format!("{label}-{width}x{height}.bgra")),
        pixels.data(),
    )
    .unwrap();
    for request in component.child_surface_requests() {
        let (w, h) = request.content_size;
        let mut pixels = PixelBuffer::new(w, h);
        component
            .paint_child_surface_raster(&request.node_key, &mut pixels, 1.0, (0, 0), false)
            .unwrap();
        std::fs::write(
            dir.join(format!("{label}-popup-{w}x{h}.bgra")),
            pixels.data(),
        )
        .unwrap();
    }
}

// cargo test -p mesh-core-frontend-runtime --release --features test-support --lib glass_first_paint_profile -- --ignored --nocapture
#[test]
#[ignore = "release-only first paint of the visible Glass surfaces"]
fn glass_first_paint_profile() {
    assert!(!cfg!(debug_assertions), "run with --release");
    let theme = theme();
    let catalog = GlassCatalog::new();
    for run in 0..6 {
        for (name, width, height) in [
            ("glass-bar", 1920, 48),
            ("glass-dock", 1920, 120),
            ("glass-widgets", 400, 1000),
        ] {
            let mut component = catalog.mount(name);
            component.set_profiling_enabled(true);
            let mut pixels = PixelBuffer::new(width, height);
            let started = std::time::Instant::now();
            component
                .paint_raster(
                    &theme,
                    SurfaceExtent::unpadded(width, height),
                    &mut pixels,
                    1.0,
                )
                .unwrap();
            eprintln!(
                "{name} first paint run={run} ms={:.3}",
                started.elapsed().as_secs_f64() * 1000.0
            );
            if run == 5 {
                super::navigation_profile::dump_stages(name, component.take_profiling_records(), 1);
            }
        }
    }
}

/// Move the held clock to the next script task, which for the bar is the
/// clock's next minute, so every tick has a new time to draw.
fn advance_to_next_task(
    clock: &mesh_core_scripting::clock::ManualClock,
    component: &FrontendSurfaceComponent,
) -> std::time::Instant {
    let due = component.next_script_task_deadline().expect("clock task");
    clock.advance(due.saturating_duration_since(mesh_core_scripting::clock::now()));
    due
}

// cargo test -p mesh-core-frontend-runtime --release --lib glass_bar_clock_tick_profile -- --ignored --nocapture
#[test]
#[ignore = "release-only glass-bar clock-tick frame-cost profile"]
fn glass_bar_clock_tick_profile() {
    assert!(!cfg!(debug_assertions), "run with --release");
    const WIDTH: u32 = 2880;
    const HEIGHT: u32 = 100;
    const TICKS: u32 = 60;
    let clock = mesh_core_scripting::clock::ManualClock::hold();
    let theme = theme();
    let mut component = host("glass-bar");
    let extent = SurfaceExtent::unpadded(WIDTH, HEIGHT);
    let mut pixels = PixelBuffer::new(WIDTH, HEIGHT);
    component
        .paint_raster(&theme, extent, &mut pixels, 1.0)
        .unwrap();
    let mut tick = |component: &mut FrontendSurfaceComponent| {
        let due = component.next_script_task_deadline().expect("clock task");
        component.run_due_script_tasks(due).unwrap();
        component
            .paint_raster(&theme, extent, &mut pixels, 1.0)
            .unwrap();
    };
    for _ in 0..4 {
        advance_to_next_task(&clock, &component);
        tick(&mut component);
    }
    for run in 0..3 {
        component.set_profiling_enabled(true);
        let _ = component.take_profiling_records();
        let mut frames = Vec::new();
        for _ in 0..TICKS {
            advance_to_next_task(&clock, &component);
            let started = std::time::Instant::now();
            tick(&mut component);
            frames.push(started.elapsed());
        }
        frames.sort();
        let total: Duration = frames.iter().sum();
        eprintln!(
            "glass-bar clock tick run={run}: mean {:.3}ms p50 {:.3}ms p90 {:.3}ms",
            total.as_secs_f64() * 1000.0 / f64::from(TICKS),
            frames[frames.len() / 2].as_secs_f64() * 1000.0,
            frames[frames.len() * 9 / 10].as_secs_f64() * 1000.0,
        );
        super::navigation_profile::dump_stages(
            "glass-bar clock tick",
            component.take_profiling_records(),
            TICKS,
        );
        component.set_profiling_enabled(false);
    }
}

fn glass_apps_payload(pinned: usize, installed: usize) -> serde_json::Value {
    let app = |index: usize, pinned: bool| {
        serde_json::json!({
            "id": format!("app-{index}"),
            "name": format!("Application {index}"),
            "icon": "",
            "pinned": pinned,
            "running": index % 3 == 0,
            "focused": index == 0,
            "windows": usize::from(index % 3 == 0),
        })
    };
    serde_json::json!({
        "available": true,
        "apps": (0..pinned).map(|index| app(index, true)).collect::<Vec<_>>(),
        "installed": (0..installed).map(|index| app(index, index < pinned)).collect::<Vec<_>>(),
    })
}

fn settle_dock(
    component: &mut FrontendSurfaceComponent,
    theme: &Theme,
    extent: SurfaceExtent,
    pixels: &mut PixelBuffer,
) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while component.wants_render() {
        assert!(
            std::time::Instant::now() < deadline,
            "the dock never settled"
        );
        component.paint_raster(theme, extent, pixels, 1.0).unwrap();
        std::thread::sleep(Duration::from_millis(8));
    }
}

/// Move the pointer off the dock and let its `:hover` transitions finish, so
/// the next sweep enters from outside like a real pointer.
fn leave_dock(
    component: &mut FrontendSurfaceComponent,
    theme: &Theme,
    extent: SurfaceExtent,
    pixels: &mut PixelBuffer,
) {
    let (width, height) = (pixels.width(), pixels.height());
    component
        .handle_input(theme, width, height, ComponentInput::PointerLeave)
        .unwrap();
    settle_dock(component, theme, extent, pixels);
}

/// Bounds of the ten pinned dock tiles once the shelf's `dock-in` entrance has
/// finished. Mid-entrance the tiles sit lower, so their centers would land on
/// the slot below each button and a hover would never reach its handler.
fn settled_dock_tiles(
    component: &mut FrontendSurfaceComponent,
    theme: &Theme,
    extent: SurfaceExtent,
    pixels: &mut PixelBuffer,
) -> Vec<(f32, f32, f32, f32)> {
    settle_dock(component, theme, extent, pixels);
    (0..10)
        .map(|index| {
            let key = reference(component, &format!("app-{index}"));
            find_node_bounds_by_key(component.last_tree.as_ref().unwrap(), &key, 0.0, 0.0).unwrap()
        })
        .collect()
}

fn count_nodes(node: &WidgetNode) -> usize {
    1 + node.children.iter().map(count_nodes).sum::<usize>()
}

// cargo test -p mesh-core-frontend-runtime --release --lib glass_dock_hover_animation_profile -- --ignored --nocapture
#[test]
#[ignore = "release-only glass-dock hover-animation frame-cost profile"]
fn glass_dock_hover_animation_profile() {
    assert!(!cfg!(debug_assertions), "run with --release");
    const WIDTH: u32 = 2880;
    const HEIGHT: u32 = 180;
    const FRAMES: u32 = 60;
    const FRAME_INTERVAL: Duration = Duration::from_millis(16);
    let installed = std::env::var("MESH_BENCH_APPS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(150);
    let theme = theme();
    let mut component = host("glass-dock");
    update(
        &mut component,
        "mesh.apps",
        glass_apps_payload(10, installed),
    );
    let extent = SurfaceExtent::unpadded(WIDTH, HEIGHT);
    let mut pixels = PixelBuffer::new(WIDTH, HEIGHT);
    let tiles = settled_dock_tiles(&mut component, &theme, extent, &mut pixels);
    let nodes = count_nodes(component.last_tree.as_ref().unwrap());
    // Transitions run on the wall clock; back-to-back paints sample them
    // mid-flight, which is the per-frame work an animation pays.
    // Like the shell, paint only frames the component asks for.
    let paint_frame = |component: &mut FrontendSurfaceComponent, pixels: &mut PixelBuffer| {
        if component.wants_render() {
            component.paint_raster(&theme, extent, pixels, 1.0).unwrap();
        }
    };
    eprintln!("glass-dock: {installed} installed apps, {nodes} nodes");
    for run in 0..3 {
        leave_dock(&mut component, &theme, extent, &mut pixels);
        component.set_profiling_enabled(true);
        let _ = component.take_profiling_records();
        let mut times = Vec::new();
        let mut visits = std::collections::BTreeMap::<String, u64>::new();
        let mut measured_frames = 0u64;
        for step in 0..FRAMES {
            // Cross to the next tile every six frames, at display pacing so
            // neighboring tiles' transitions overlap as they do on screen.
            std::thread::sleep(FRAME_INTERVAL);
            let (left, top, right, bottom) = tiles[(step as usize / 6) % tiles.len()];
            let begun = std::time::Instant::now();
            if step % 6 == 0 {
                component
                    .handle_input(
                        &theme,
                        WIDTH,
                        HEIGHT,
                        ComponentInput::PointerMove {
                            x: (left + right) / 2.0,
                            y: (top + bottom) / 2.0,
                        },
                    )
                    .unwrap();
            }
            paint_frame(&mut component, &mut pixels);
            times.push(begun.elapsed());
            if let Some(snapshot) = component.take_invalidation_snapshot() {
                if !snapshot.node_visits.is_empty() {
                    measured_frames += 1;
                    for (pass, count) in snapshot.node_visits {
                        *visits.entry(pass).or_default() += count;
                    }
                }
            }
        }
        times.sort();
        let total: Duration = times.iter().sum();
        eprintln!(
            "glass-dock hover run={run}: mean {:.3}ms p50 {:.3}ms p90 {:.3}ms",
            total.as_secs_f64() * 1000.0 / f64::from(FRAMES),
            times[times.len() / 2].as_secs_f64() * 1000.0,
            times[times.len() * 9 / 10].as_secs_f64() * 1000.0,
        );
        super::navigation_profile::dump_stages(
            "glass-dock hover",
            component.take_profiling_records(),
            FRAMES,
        );
        for (pass, count) in visits {
            eprintln!(
                "node-visits {pass}: total={count} frames={measured_frames} mean={:.1}",
                count as f64 / measured_frames.max(1) as f64
            );
        }
        component.set_profiling_enabled(false);
    }
}

fn d9_report(metric: &str, mut samples: Vec<Duration>) {
    assert!(!samples.is_empty());
    samples.sort();
    let at = |fraction: f64| {
        samples[((samples.len() - 1) as f64 * fraction).round() as usize].as_secs_f64() * 1000.0
    };
    println!("MESH_PERF metric={metric} value={:.6}", at(0.9));
    eprintln!(
        "{metric}: n={} p50={:.3}ms p90={:.3}ms",
        samples.len(),
        at(0.5),
        at(0.9)
    );
}

#[test]
fn dashboard_inbox_distinguishes_unavailable_empty_and_populated_states() {
    let mut component = host("glass-dashboard");
    let notification = serde_json::json!({
        "id": 1, "summary": "Build complete", "body": "", "app_name": "Builder",
        "app_icon": "", "image": "", "actions": [], "urgency": 1, "time": 0.0, "popup": false
    });
    for (available, has_item) in [(true, true), (false, true), (false, false), (true, false)] {
        let items: Vec<_> = has_item.then_some(&notification).into_iter().collect();
        update(
            &mut component,
            "mesh.notifications",
            serde_json::json!({"available": available, "dnd": true, "notifications": items}),
        );
        paint(&mut component, 1280, 800);
        // The notifications model reads as empty while its service is away.
        let has_item = available && has_item;
        let text = rendered_text(&component);
        for (label, visible) in [
            ("Build complete", has_item),
            ("You're all caught up", available && !has_item),
            ("Notifications unavailable", !available),
        ] {
            assert_eq!(text.iter().any(|entry| entry == label), visible, "{text:?}");
        }
        let tree = component.last_tree.as_ref().unwrap();
        let mut controls = vec![
            ("Do not disturb", !available),
            ("Clear all", !available || !has_item),
        ];
        if has_item {
            // A notification without a default action has nothing to open.
            controls.extend([("Build complete", true), ("Dismiss", false)]);
        }
        for (label, disabled) in controls {
            let button = first_node_with_attr(tree, "aria-label", label).unwrap();
            assert_eq!(
                button
                    .state
                    .contains(mesh_core_elements::NodeState::DISABLED),
                disabled,
                "{label} with notifications available={available}, present={has_item}"
            );
        }
    }
}

fn dashboard_payloads(component: &mut FrontendSurfaceComponent) {
    update(
        component,
        "mesh.system",
        serde_json::json!({"available":true,"cpu":37,"memory":52,"uptime":93_784}),
    );
    update(
        component,
        "mesh.media",
        serde_json::json!({"available":true,"playing":true,"title":"Track","artist":"Artist","position":42,"length":215}),
    );
    update(
        component,
        "mesh.weather",
        serde_json::json!({"available":true,"location":"Bratislava","temperature":17,"unit":"C","condition":"cloudy","is_day":true}),
    );
}

// Each sample mounts the dashboard, delivers its services and paints the
// first frame: the work a first open pays before anything is on screen.
#[test]
#[ignore = "D9 release workload budget: glass dashboard mount through first raster"]
fn d9_glass_dashboard_open() {
    assert!(!cfg!(debug_assertions), "run with --release");
    const WIDTH: u32 = 1920;
    const HEIGHT: u32 = 1080;
    let theme = theme();
    let catalog = GlassCatalog::new();
    let extent = SurfaceExtent::unpadded(WIDTH, HEIGHT);
    let mut samples = Vec::new();
    let mut last = None;
    for _ in 0..12 {
        let mut pixels = PixelBuffer::new(WIDTH, HEIGHT);
        let started = std::time::Instant::now();
        let mut component = catalog.mount("glass-dashboard");
        dashboard_payloads(&mut component);
        component
            .paint_raster(&theme, extent, &mut pixels, 1.0)
            .unwrap();
        samples.push(started.elapsed());
        let texts = rendered_text(&component);
        assert!(texts.iter().any(|text| text == "Bratislava"), "{texts:?}");
        last = Some((component, pixels));
    }
    // The first frame starts the entrance from transparent; the opened
    // dashboard shows once it has run.
    let (mut component, mut pixels) = last.unwrap();
    std::thread::sleep(Duration::from_millis(450));
    component
        .paint_raster(&theme, extent, &mut pixels, 1.0)
        .unwrap();
    assert!(
        pixels.data().chunks_exact(4).any(|pixel| pixel[3] > 0),
        "opened dashboard must paint pixels"
    );
    d9_report("d9_glass_dashboard_open_p90_ms", samples);
}

// Only frames the component asks for are timed, like the shell's frame
// callbacks; the first pass covers the shelf's `dock-in` entrance.
#[test]
#[ignore = "D9 release workload budget: glass dock hover animation frames"]
fn d9_glass_dock_animation() {
    assert!(!cfg!(debug_assertions), "run with --release");
    const WIDTH: u32 = 2880;
    const HEIGHT: u32 = 180;
    let theme = theme();
    let mut component = host("glass-dock");
    update(&mut component, "mesh.apps", glass_apps_payload(10, 150));
    let extent = SurfaceExtent::unpadded(WIDTH, HEIGHT);
    let mut pixels = PixelBuffer::new(WIDTH, HEIGHT);
    component
        .paint_raster(&theme, extent, &mut pixels, 1.0)
        .unwrap();
    let tiles: Vec<_> = (0..10)
        .map(|index| {
            let key = reference(&component, &format!("app-{index}"));
            find_node_bounds_by_key(component.last_tree.as_ref().unwrap(), &key, 0.0, 0.0).unwrap()
        })
        .collect();
    let mut samples = Vec::new();
    for step in 0..180usize {
        let started = std::time::Instant::now();
        if step % 6 == 0 {
            let (left, top, right, bottom) = tiles[(step / 6) % tiles.len()];
            component
                .handle_input(
                    &theme,
                    WIDTH,
                    HEIGHT,
                    ComponentInput::PointerMove {
                        x: (left + right) / 2.0,
                        y: (top + bottom) / 2.0,
                    },
                )
                .unwrap();
        }
        if component.wants_render() {
            component
                .paint_raster(&theme, extent, &mut pixels, 1.0)
                .unwrap();
            samples.push(started.elapsed());
        }
    }
    assert!(
        samples.len() >= 30,
        "hover must animate: {} frames",
        samples.len()
    );
    d9_report("d9_glass_dock_frame_p90_ms", samples);
}

#[test]
#[ignore = "release scene recording profile against pending Settings wallpaper decodes"]
fn dock_scene_cache_while_settings_loads_wallpaper_previews() {
    use mesh_core_render::{ResourcePaintConsumer, SurfaceCanvas, prepared_scene::SceneCanvas};

    let extent = SurfaceExtent::unpadded(1920, 180);
    let theme = theme();
    let catalog = GlassCatalog::new();
    let mut dock = catalog.mount("glass-dock");
    update(&mut dock, "mesh.apps", glass_apps_payload(10, 150));
    let mut raster = PixelBuffer::new(1920, 180);
    dock.paint_raster(&theme, extent, &mut raster, 1.0).unwrap();
    let tiles = settled_dock_tiles(&mut dock, &theme, extent, &mut raster);
    mesh_core_render::set_resource_completion_waker(Some(Arc::new(|| {})));

    let mut interfaces = super::super::debug::settings_catalog();
    let glass_interfaces = catalog.interfaces.build();
    for contract in glass_interfaces.contracts_for("mesh.wallpapers") {
        interfaces.register_contract(contract);
    }
    for provider in glass_interfaces.providers_for("mesh.wallpapers") {
        interfaces.register_provider(provider);
    }
    let mut settings = real_frontend_module_component("@mesh/settings", interfaces);
    let settings_extent = SurfaceExtent::unpadded(920, 900);
    let mut pixels = PixelBuffer::new(920, 900);
    settings.paint_raster(&default_theme(), settings_extent, &mut pixels, 1.0).unwrap();
    settings.call_namespaced_handler(
        "__mesh_embed__::@mesh/settings::showAppearance", &[],
    ).unwrap();

    for (scoped, files) in [
        (false, ["08-material-desktop.png", "05-retro-desktop.png", "07-dark-dashboard.png"]),
        (true, ["liquid-glass-settings.png", "02-pink-dashboard.png", "06-aero-desktop.png"]),
    ] {
        leave_dock(&mut dock, &theme, extent, &mut raster);
        let wallpapers = files.into_iter().map(|file| {
            let path = root().join("docs/reference/shells").join(file);
            serde_json::json!({"path": path, "name": file, "thumbnail": path})
        }).collect::<Vec<_>>();
        update(&mut settings, "mesh.wallpapers", serde_json::json!({"wallpapers": wallpapers}));
        let previews = ResourcePaintConsumer::with_pending_tracking();
        {
            let _scope = previews.enter();
            settings.paint_raster(&default_theme(), settings_extent, &mut pixels, 1.0).unwrap();
        }
        assert!(mesh_core_render::icon_raster_jobs_pending(), "Settings must queue wallpaper preview rasters");
        let consumer = if scoped {
            ResourcePaintConsumer::with_pending_tracking()
        } else {
            ResourcePaintConsumer::default()
        };
        let _scope = consumer.enter();
        let mut canvas = SurfaceCanvas::Scene(SceneCanvas::new(1920, 180).unwrap());
        let mut metrics = mesh_core_render::prepared_scene::ScenePreparationMetrics::default();
        let mut overlap_frames = 0;
        let started = std::time::Instant::now();
        for &(left, top, right, bottom) in tiles.iter().cycle().take(30) {
            dock.handle_input(&theme, 1920, 180, ComponentInput::PointerMove {
                x: (left + right) / 2.0,
                y: (top + bottom) / 2.0,
            }).unwrap();
            dock.request_resource_paint(None);
            dock.paint(&theme, extent, &mut canvas, 1.0).unwrap();
            if previews.pending_requests().is_some_and(|count| count > 0) {
                let SurfaceCanvas::Scene(scene) = &mut canvas else { unreachable!() };
                let frame = scene.preparation_metrics();
                metrics.recorded_nodes += frame.recorded_nodes;
                metrics.reused_nodes += frame.reused_nodes;
                overlap_frames += 1;
            }
        }
        eprintln!("dock hover (scoped={scoped}, 30 frames, {overlap_frames} with previews pending): {:?}, {metrics:?}", started.elapsed());
        assert!(overlap_frames > 1);
        if scoped {
            assert!(metrics.reused_nodes > 0);
        } else {
            assert_eq!(metrics.reused_nodes, 0);
        }
    }
    mesh_core_render::set_resource_completion_waker(None);
}

#[test]
#[ignore = "D9 release workload budget: glass bar clock tick through raster"]
fn d9_glass_bar_clock_tick() {
    assert!(!cfg!(debug_assertions), "run with --release");
    const WIDTH: u32 = 2880;
    const HEIGHT: u32 = 100;
    let clock = mesh_core_scripting::clock::ManualClock::hold();
    let theme = theme();
    let mut component = host("glass-bar");
    let extent = SurfaceExtent::unpadded(WIDTH, HEIGHT);
    let mut pixels = PixelBuffer::new(WIDTH, HEIGHT);
    component
        .paint_raster(&theme, extent, &mut pixels, 1.0)
        .unwrap();
    let mut samples = Vec::new();
    let mut shown = rendered_text(&component);
    for tick in 1..=64 {
        let due = advance_to_next_task(&clock, &component);
        let started = std::time::Instant::now();
        component.run_due_script_tasks(due).unwrap();
        component
            .paint_raster(&theme, extent, &mut pixels, 1.0)
            .unwrap();
        let elapsed = started.elapsed();
        let text = rendered_text(&component);
        assert_ne!(text, shown, "tick {tick} drew no new time");
        shown = text;
        if tick > 4 {
            samples.push(elapsed);
        }
    }
    d9_report("d9_glass_clock_tick_p90_ms", samples);
}

#[test]
fn glass_bar_centers_calendar_independently_of_media_width() {
    let mut component = host("glass-bar");
    for width in [1920, 1000, 1600] {
        for title in ["", "A short title", "A longer title that changes the media pill width"] {
            update(
                &mut component,
                "mesh.media",
                serde_json::json!({
                    "available": true, "player": "test", "title": title,
                    "playback_state": "playing", "artist": "Artist",
                }),
            );
            paint(&mut component, width, 100);
            paint(&mut component, width, 100);
            let tree = component.last_tree.as_ref().unwrap();
            let bar = first_node_by_class(tree, "bar").unwrap().layout;
            let clock = first_node_with_ref(tree, "glassCalendar").unwrap().layout;
            let offset = clock.x + clock.width / 2.0 - (bar.x + bar.width / 2.0);
            assert!(offset.abs() <= 1.0, "clock offset {offset} at {width} for {title}");
            assert!(first_node_with_ref(tree, "glassRecorder").is_none());
        }
    }
}

fn launcher_wrapper(component: &FrontendSurfaceComponent) -> &WidgetNode {
    fn find(node: &WidgetNode) -> Option<&WidgetNode> {
        if node.is_promoted_popover()
            && node.children.first().is_some_and(|popover| {
                popover
                    .attributes
                    .get(Prop::Class)
                    .is_some_and(|class| class.contains("launcher-shell"))
            })
        {
            return Some(node);
        }
        node.children.iter().find_map(find)
    }
    find(component.last_tree.as_ref().unwrap()).expect("launcher popover wrapper")
}

#[test]
fn closed_popover_subtree_is_skipped_until_it_opens_or_exits() {
    let mut component = host("glass-dock");
    update(&mut component, "mesh.apps", glass_apps_payload(4, 24));
    paint(&mut component, 1920, 180);
    paint(&mut component, 1920, 180);
    let wrapper = launcher_wrapper(&component);
    assert!(component.is_dormant_popover_wrapper(wrapper));
    let popover = &wrapper.children[0];
    let popover_id = popover.id;
    let popover_key = popover.mesh_key().unwrap().to_owned();

    press(&mut component, "glassLauncher", 1920, 180);
    assert_eq!(component.child_surface_requests().len(), 1);
    assert!(!component.is_dormant_popover_wrapper(launcher_wrapper(&component)));
    paint(&mut component, 1920, 180);

    component
        .handle_input(
            &theme(),
            1920,
            180,
            ComponentInput::KeyPressed {
                key: "Escape".into(),
                modifiers: Default::default(),
            },
        )
        .unwrap();
    paint(&mut component, 1920, 180);
    assert!(component.child_surface_requests().is_empty());
    assert!(component.is_dormant_popover_wrapper(launcher_wrapper(&component)));

    // The shell keeps the popup mapped for its exit: the subtree must sample
    // again, transitioning from the resting style it showed while closed.
    component.set_closing_child_keys([popover_key].into_iter().collect());
    assert!(!component.is_dormant_popover_wrapper(launcher_wrapper(&component)));
    paint(&mut component, 1920, 180);
    assert!(
        component.transitions.contains_key(popover_id),
        "the exit class must start the launcher's own transition"
    );
}

// cargo test -p mesh-core-frontend-runtime --release --lib glass_dashboard_spectrum_profile -- --ignored --nocapture
#[test]
#[ignore = "release-only glass-dashboard spectrum frame-cost profile"]
fn glass_dashboard_spectrum_profile() {
    assert!(!cfg!(debug_assertions), "run with --release");
    const WIDTH: u32 = 1920;
    const HEIGHT: u32 = 1080;
    const FRAMES: u32 = 120;
    let theme = theme();
    let mut component = host("glass-dashboard");
    component.force_full_template_build = std::env::var_os("MESH_BENCH_FORCE_TEMPLATE").is_some();
    dashboard_payloads(&mut component);
    let extent = SurfaceExtent::unpadded(WIDTH, HEIGHT);
    let mut pixels = PixelBuffer::new(WIDTH, HEIGHT);
    let mut frame = |component: &mut FrontendSurfaceComponent, index: u32| {
        let bars: Vec<f64> = (0..32)
            .map(|bar| (f64::from((index * 7 + bar * 13) % 100)) / 100.0)
            .collect();
        update(
            component,
            "mesh.visualizer",
            serde_json::json!({"available":true,"active":true,"bars":bars}),
        );
        component
            .paint_raster(&theme, extent, &mut pixels, 1.0)
            .unwrap();
    };
    for index in 0..30 {
        frame(&mut component, index);
    }
    eprintln!(
        "glass-dashboard: {} nodes",
        count_nodes(component.last_tree.as_ref().unwrap())
    );
    for run in 0..3 {
        component.set_profiling_enabled(true);
        let _ = component.take_profiling_records();
        let mut times = Vec::new();
        let mut visits = std::collections::BTreeMap::<String, u64>::new();
        let mut measured_frames = 0u64;
        for index in 0..FRAMES {
            let begun = std::time::Instant::now();
            frame(&mut component, 30 + run * FRAMES + index);
            times.push(begun.elapsed());
            if let Some(snapshot) = component.take_invalidation_snapshot() {
                if !snapshot.node_visits.is_empty() {
                    measured_frames += 1;
                    for (pass, count) in snapshot.node_visits {
                        *visits.entry(pass).or_default() += count;
                    }
                }
            }
        }
        times.sort();
        let total: Duration = times.iter().sum();
        eprintln!(
            "glass-dashboard spectrum run={run}: mean {:.3}ms p50 {:.3}ms p90 {:.3}ms",
            total.as_secs_f64() * 1000.0 / f64::from(FRAMES),
            times[times.len() / 2].as_secs_f64() * 1000.0,
            times[times.len() * 9 / 10].as_secs_f64() * 1000.0,
        );
        super::navigation_profile::dump_stages(
            "glass-dashboard spectrum",
            component.take_profiling_records(),
            FRAMES,
        );
        for (pass, count) in visits {
            eprintln!(
                "node-visits {pass}: total={count} frames={measured_frames} mean={:.1}",
                count as f64 / measured_frames.max(1) as f64
            );
        }
        component.set_profiling_enabled(false);
    }
}

#[test]
fn glass_settings_trigger_keeps_its_icon_centered_when_popup_opens() {
    let mut component = host("glass-bar");
    Arc::make_mut(&mut component.settings)
        .set_namespace("shell", serde_json::json!({"motion":{"reduced":true}}));
    for open in [false, true] {
        paint(&mut component, 2880, 100);
        if open {
            press(&mut component, "glassControls", 2880, 100);
            paint(&mut component, 2880, 100);
        }
        let trigger =
            first_node_with_ref(component.last_tree.as_ref().unwrap(), "glassControls").unwrap();
        let icon = first_node_by_class(trigger, "status-glyph").unwrap();
        assert!(
            (icon.layout.x + icon.layout.width / 2.0
                - trigger.layout.x
                - trigger.layout.width / 2.0)
                .abs()
                < 0.5,
            "open={open}, trigger={:?}, icon={:?}",
            trigger.layout,
            icon.layout
        );
        assert!(
            (icon.layout.y + icon.layout.height / 2.0
                - trigger.layout.y
                - trigger.layout.height / 2.0)
                .abs()
                < 0.5,
            "open={open}, trigger={:?}, icon={:?}",
            trigger.layout,
            icon.layout
        );
    }
}

/// The workspace markers of a painted bar, in order.
fn workspace_markers(component: &FrontendSurfaceComponent) -> &[WidgetNode] {
    let tree = component.last_tree.as_ref().unwrap();
    &first_node_by_class(tree, "workspace-strip").unwrap().children
}

/// The glass theme lifts a hovered workspace dot by 3px. Its button keeps
/// still, so a pointer resting on the dot's bottom edge, or on the button's,
/// must stay hovered instead of un-hovering as the dot rises, then
/// re-hovering as it drops back, every few frames.
#[test]
fn glass_bar_pill_hover_is_stable_at_its_lifted_edge() {
    const WIDTH: u32 = 1440;
    const HEIGHT: u32 = 100;
    let theme = theme();
    let mut component = host("glass-bar");
    let extent = SurfaceExtent::unpadded(WIDTH, HEIGHT);
    let mut pixels = PixelBuffer::new(WIDTH, HEIGHT);
    update(
        &mut component,
        "mesh.wm",
        serde_json::json!({"available":true,"active_workspace":1,"active_window":null,
            "workspaces":[{"id":1,"name":"1","windows":2}]}),
    );
    settle_dock(&mut component, &theme, extent, &mut pixels);
    let tree = component.last_tree.as_ref().unwrap();
    let bounds = |node: &WidgetNode| {
        find_node_bounds_by_key(tree, node.mesh_key().unwrap(), 0.0, 0.0).unwrap()
    };
    let marker = &workspace_markers(&component)[1];
    let (left, _, right, button_bottom) = bounds(marker);
    let dot_bottom = bounds(&marker.children[0]).3;
    assert!(dot_bottom < button_bottom);
    let hovered = |component: &FrontendSurfaceComponent| {
        workspace_markers(component)[1]
            .state
            .contains(mesh_core_elements::NodeState::HOVERED)
    };
    let mut move_to = |component: &mut FrontendSurfaceComponent, x: f32, y: f32| {
        component
            .handle_input(&theme, WIDTH, HEIGHT, ComponentInput::PointerMove { x, y })
            .unwrap();
        component
            .paint_raster(&theme, extent, &mut pixels, 1.0)
            .unwrap();
    };
    let x = (left + right) / 2.0;
    for edge in [dot_bottom, button_bottom] {
        let mut states = Vec::new();
        for _ in 0..30 {
            move_to(&mut component, x, edge - 1.0);
            states.push(hovered(&component));
            std::thread::sleep(Duration::from_millis(16));
        }
        assert!(states.iter().all(|&state| state), "{states:?}");
        let lift = workspace_markers(&component)[1].children[0]
            .computed_style
            .transform
            .translate_y;
        assert!(lift < -2.0, "the dot rises under the pointer: {lift}");
    }

    move_to(&mut component, x, button_bottom + 4.0);
    assert!(
        !hovered(&component),
        "leaving the resting box still un-hovers"
    );
}

/// The active marker is a pill and the others are circles. On a switch the new
/// one stretches while the old one shrinks, and the strip's outer edges hold
/// still, so the pill reads as sliding towards the new workspace.
#[test]
fn glass_bar_active_workspace_pill_scales_up_from_circle() {
    const WIDTH: u32 = 1440;
    const HEIGHT: u32 = 100;
    const CIRCLE: f32 = 13.0;
    const PILL: f32 = 42.0;
    let theme = theme();
    let mut component = host("glass-bar");
    let extent = SurfaceExtent::unpadded(WIDTH, HEIGHT);
    let mut pixels = PixelBuffer::new(WIDTH, HEIGHT);
    let activate = |component: &mut FrontendSurfaceComponent, id: u32| {
        update(
            component,
            "mesh.wm",
            serde_json::json!({
                "available": true,
                "active_workspace": id,
                "active_window": null,
                "workspaces": [
                    {"id": 1, "name": "1", "windows": 1},
                    {"id": 2, "name": "2", "windows": 0}
                ]
            }),
        );
        assert!(component.wants_render());
    };
    let boxes = |component: &FrontendSurfaceComponent| {
        let markers = workspace_markers(component);
        let painted = |node: &WidgetNode| node.paint_geometry.unwrap_or(node.layout);
        (painted(&markers[0]), painted(&markers[1]))
    };
    activate(&mut component, 1);
    settle_dock(&mut component, &theme, extent, &mut pixels);
    let (first, second) = boxes(&component);
    assert_eq!((first.width, second.width), (PILL, CIRCLE));
    let (start, end) = (first.x, second.x + second.width);

    // A higher workspace grows from its left edge, a lower one from its right.
    for (id, direction, origin) in [(2, "ws-active-right", 0.0), (1, "ws-active-left", PILL)] {
        activate(&mut component, id);
        let index = id as usize - 1;
        let mut widths = Vec::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while component.wants_render() {
            assert!(
                std::time::Instant::now() < deadline,
                "the strip never settled"
            );
            component
                .paint_raster(&theme, extent, &mut pixels, 1.0)
                .unwrap();
            let (first, second) = boxes(&component);
            assert!(
                (first.x - start).abs() <= 1.0 && (second.x + second.width - end).abs() <= 1.0,
                "the strip's edges move: {first:?} {second:?}"
            );
            widths.push(if index == 0 { first.width } else { second.width });
            std::thread::sleep(Duration::from_millis(8));
        }
        assert!(
            widths
                .iter()
                .any(|width| (CIRCLE + 1.0..PILL - 1.0).contains(width)),
            "the pill grows over several frames: {widths:?}"
        );
        let markers = workspace_markers(&component);
        assert_eq!(markers[index].layout.width, PILL);
        assert_eq!(markers[1 - index].layout.width, CIRCLE);
        let class = markers[index].attributes.get(Prop::Class).unwrap();
        assert!(class.contains(direction), "{class}");
        assert_eq!(
            markers[index]
                .computed_style
                .transform_origin
                .x
                .resolve(PILL),
            origin
        );
    }
}

fn first_open_report(label: &str, samples: &mut [Duration]) {
    samples.sort();
    eprintln!(
        "{label}: n={} min {:.3}ms p50 {:.3}ms max {:.3}ms",
        samples.len(),
        samples[0].as_secs_f64() * 1000.0,
        samples[samples.len() / 2].as_secs_f64() * 1000.0,
        samples[samples.len() - 1].as_secs_f64() * 1000.0,
    );
}

// Synchronous work between the user's open and the first painted frame of
// the launcher popover and the wallpaper picker. Resource decoding stays on
// the broker's workers and is not included.
// cargo test -p mesh-core-frontend-runtime --release --lib glass_first_open_profile -- --ignored --nocapture
#[test]
#[ignore = "release-only glass launcher and wallpaper-picker first-open profile"]
fn glass_first_open_profile() {
    const ROUNDS: usize = 5;
    let installed = std::env::var("MESH_BENCH_APPS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(150);
    let theme = theme();
    let catalog = GlassCatalog::new();

    let (width, height) = (2880, 180);
    let extent = SurfaceExtent::unpadded(width, height);
    let mut pixels = PixelBuffer::new(width, height);
    let mut component = catalog.mount("glass-dock");
    update(
        &mut component,
        "mesh.apps",
        glass_apps_payload(10, installed),
    );
    settle_dock(&mut component, &theme, extent, &mut pixels);
    eprintln!(
        "glass-dock: {installed} installed apps, {} nodes",
        count_nodes(component.last_tree.as_ref().unwrap())
    );
    let mut samples = Vec::new();
    for round in 0..ROUNDS {
        component.set_profiling_enabled(round == ROUNDS - 1);
        let _ = component.take_profiling_records();
        let started = std::time::Instant::now();
        component.focused_key = Some(reference(&component, "glassLauncher"));
        component
            .handle_input(
                &theme,
                width,
                height,
                ComponentInput::KeyPressed {
                    key: "Enter".into(),
                    modifiers: Default::default(),
                },
            )
            .unwrap();
        let input_done = started.elapsed();
        component
            .paint_raster(&theme, extent, &mut pixels, 1.0)
            .unwrap();
        let dock_done = started.elapsed();
        let request = component
            .child_surface_requests()
            .into_iter()
            .next()
            .expect("launcher popup");
        // The shell marks the popup entering while it creates the surface,
        // then clears the marker for the next frame.
        let mut lifecycle_paint = |component: &mut FrontendSurfaceComponent, keys| {
            component.set_entering_child_keys(keys);
            let started = std::time::Instant::now();
            component
                .paint_raster(&theme, extent, &mut pixels, 1.0)
                .unwrap();
            started.elapsed().as_secs_f64() * 1000.0
        };
        let entering = lifecycle_paint(&mut component, HashSet::from([request.node_key.clone()]));
        let entered = lifecycle_paint(&mut component, HashSet::new());
        let popup_started = std::time::Instant::now();
        let (w, h) = request.content_size;
        let mut popup = PixelBuffer::new(w, h);
        component
            .paint_child_surface_raster(&request.node_key, &mut popup, 1.0, (0, 0), false)
            .unwrap();
        samples.push(started.elapsed());
        eprintln!(
            "launcher round {round}: input {:.3}ms, dock paint {:.3}ms, entering {entering:.3}ms, entered {entered:.3}ms, popup paint {:.3}ms",
            input_done.as_secs_f64() * 1000.0,
            (dock_done - input_done).as_secs_f64() * 1000.0,
            popup_started.elapsed().as_secs_f64() * 1000.0,
        );
        if round == ROUNDS - 1 {
            super::navigation_profile::dump_stages(
                "launcher open",
                component.take_profiling_records(),
                1,
            );
        }
        component
            .handle_input(
                &theme,
                width,
                height,
                ComponentInput::KeyPressed {
                    key: "Escape".into(),
                    modifiers: Default::default(),
                },
            )
            .unwrap();
        settle_dock(&mut component, &theme, extent, &mut pixels);
    }
    first_open_report("launcher open", &mut samples);

    let (width, height) = (2880, 1800);
    let extent = SurfaceExtent::unpadded(width, height);
    let mut pixels = PixelBuffer::new(width, height);
    let mut component = catalog.mount("glass-wallpapers");
    let wallpapers: Vec<_> = (0..6)
        .map(|index| {
            serde_json::json!({
                "path": format!("/walls/{index}.png"),
                "name": format!("wall {index}"),
                "thumbnail": "",
                "color": "#334455",
            })
        })
        .collect();
    update(
        &mut component,
        "mesh.wallpapers",
        serde_json::json!({"available": true, "directory": "/walls", "wallpapers": wallpapers}),
    );
    component
        .paint_raster(&theme, extent, &mut pixels, 1.0)
        .unwrap();
    let id = "@mesh/glass-wallpapers".to_owned();
    let mut samples = Vec::new();
    for round in 0..ROUNDS {
        component
            .handle_core_event(&CoreEvent::SurfaceVisibilityChanged {
                surface_id: id.clone(),
                visible: false,
            })
            .unwrap();
        component.set_profiling_enabled(round == ROUNDS - 1);
        let _ = component.take_profiling_records();
        let started = std::time::Instant::now();
        component
            .handle_core_event(&CoreEvent::SurfaceVisibilityChanged {
                surface_id: id.clone(),
                visible: true,
            })
            .unwrap();
        // Until the first frame in resting styles, without the entrance pose.
        loop {
            component
                .paint_raster(&theme, extent, &mut pixels, 1.0)
                .unwrap();
            let entering = component.last_tree.as_ref().is_some_and(|tree| {
                tree.state
                    .contains(mesh_core_elements::NodeState::SURFACE_ENTERING)
            });
            if !entering {
                break;
            }
        }
        samples.push(started.elapsed());
        if round == ROUNDS - 1 {
            super::navigation_profile::dump_stages(
                "wallpaper picker open",
                component.take_profiling_records(),
                1,
            );
        }
    }
    first_open_report("wallpaper picker open", &mut samples);
}

#[test]
fn exiting_glass_surface_stops_exporting_compositor_blur() {
    let theme = theme();
    let clock = mesh_core_scripting::clock::ManualClock::hold();
    let mut component = host("glass-dashboard");
    let extent = SurfaceExtent::unpadded(1920, 1080);
    let mut pixels = PixelBuffer::new(1920, 1080);
    component
        .paint_raster(&theme, extent, &mut pixels, 1.0)
        .unwrap();
    clock.advance(Duration::from_secs(1));
    component
        .paint_raster(&theme, extent, &mut pixels, 1.0)
        .unwrap();
    assert!(!component.display_list_blur_regions().is_empty());

    component.set_surface_exiting(true);
    component
        .paint_raster(&theme, extent, &mut pixels, 1.0)
        .unwrap();
    assert!(
        component.display_list_blur_regions().is_empty(),
        "compositor blur cannot fade with the content"
    );

    component.set_surface_exiting(false);
    component
        .paint_raster(&theme, extent, &mut pixels, 1.0)
        .unwrap();
    clock.advance(Duration::from_secs(1));
    component
        .paint_raster(&theme, extent, &mut pixels, 1.0)
        .unwrap();
    assert!(!component.display_list_blur_regions().is_empty());
}

#[test]
fn glass_exit_settles_before_the_root_opacity_duration() {
    let theme = theme();
    let clock = mesh_core_scripting::clock::ManualClock::hold();
    let frame = std::time::Duration::from_millis(8);
    for module in ["glass-dashboard", "glass-wallpapers"] {
        let mut component = host(module);
        let extent = SurfaceExtent::unpadded(1920, 1080);
        let mut pixels = PixelBuffer::new(1920, 1080);
        component
            .paint_raster(&theme, extent, &mut pixels, 1.0)
            .unwrap();
        let declared = std::time::Duration::from_millis(component.hide_transition_ms());
        assert!(
            !declared.is_zero(),
            "{module}: root declares an opacity transition"
        );

        component.set_surface_exiting(true);
        assert!(
            !component.exit_settled(),
            "{module}: nothing has animated before the exit frame paints"
        );
        let mut settled = std::time::Duration::ZERO;
        component
            .paint_raster(&theme, extent, &mut pixels, 1.0)
            .unwrap();
        assert!(
            !component.exit_settled(),
            "{module}: the exit transitions are running"
        );
        while !component.exit_settled() && settled < declared * 2 {
            clock.advance(frame);
            settled += frame;
            component
                .paint_raster(&theme, extent, &mut pixels, 1.0)
                .unwrap();
        }
        assert!(
            component.exit_settled() && settled < declared,
            "{module}: exit settled after {settled:?}; the root declares {declared:?}"
        );

        component.set_surface_exiting(false);
        assert!(!component.exit_settled());
    }
}

#[test]
fn glass_labels_follow_locale_changes() {
    let catalog = GlassCatalog::new();
    let mut locale = mesh_core_locale::LocaleEngine::from_snapshot(catalog.locale.snapshot());
    for module in ["glass-bar", "glass-widgets"] {
        let path = root()
            .join("modules/frontend")
            .join(module)
            .join("config/i18n/sk.json");
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        locale.load_module_catalog(
            &format!("@mesh/{module}"),
            mesh_core_locale::compile_catalog("sk", &json),
        );
    }
    let mut bar = catalog.mount("glass-bar");
    let mut widgets = catalog.mount("glass-widgets");
    bar.handle_service_event(&ServiceEvent::Updated {
        service: "mesh.audio".into(),
        source_module: "@test/glass-services".into(),
        payload: serde_json::json!({"available": false}),
    })
    .unwrap();
    paint(&mut bar, 1440, 80);
    paint(&mut widgets, 1000, 600);
    let bar_tree = bar.last_tree.as_ref().unwrap();
    assert_eq!(
        volume_chip(bar_tree)
            .attributes
            .get(Prop::AriaLabel)
            .map(String::as_str),
        Some("Sound unavailable")
    );
    assert_eq!(
        first_node_with_ref(bar_tree, "glassTray")
            .unwrap()
            .attributes
            .get(Prop::AriaLabel)
            .map(String::as_str),
        Some("System tray")
    );
    let widgets_tree = widgets.last_tree.as_ref().unwrap();
    assert_eq!(
        first_node_by_class(widgets_tree, "media-title")
            .unwrap()
            .attributes
            .get(Prop::Content)
            .map(String::as_str),
        Some("Nothing playing")
    );
    locale.set_locale("sk");
    bar.locale_changed(&locale).unwrap();
    widgets.locale_changed(&locale).unwrap();
    paint(&mut bar, 1440, 80);
    paint(&mut widgets, 1000, 600);
    let bar_tree = bar.last_tree.as_ref().unwrap();
    assert_eq!(
        volume_chip(bar_tree)
            .attributes
            .get(Prop::AriaLabel)
            .map(String::as_str),
        Some("Zvuk nie je dostupný")
    );
    assert_eq!(
        first_node_with_ref(bar_tree, "glassTray")
            .unwrap()
            .attributes
            .get(Prop::AriaLabel)
            .map(String::as_str),
        Some("Systémová lišta")
    );
    assert_eq!(
        first_node_by_class(bar_tree, "ws")
            .unwrap()
            .attributes
            .get(Prop::AriaLabel)
            .map(String::as_str),
        Some("Pracovná plocha 1")
    );
    let widgets_tree = widgets.last_tree.as_ref().unwrap();
    assert_eq!(
        first_node_by_class(widgets_tree, "media-title")
            .unwrap()
            .attributes
            .get(Prop::Content)
            .map(String::as_str),
        Some("Nič sa neprehráva")
    );
    assert_eq!(
        first_node_by_class(widgets_tree, "weather-condition")
            .unwrap()
            .attributes
            .get(Prop::Content)
            .map(String::as_str),
        Some("Čaká sa na predpoveď")
    );
    widgets.handle_service_event(&ServiceEvent::Updated {
        service: "mesh.weather".into(),
        source_module: "@test/glass-services".into(),
        payload: serde_json::json!({"available": true, "location": "", "condition": "rain", "temperature": 8, "feels_like": 6, "is_day": true, "hourly": []}),
    }).unwrap();
    paint(&mut widgets, 1000, 600);
    let tree = widgets.last_tree.as_ref().unwrap();
    assert_eq!(
        first_node_by_class(tree, "weather-condition")
            .unwrap()
            .attributes
            .get(Prop::Content)
            .map(String::as_str),
        Some("Dážď")
    );
    assert_eq!(
        first_node_by_class(tree, "weather-feels")
            .unwrap()
            .attributes
            .get(Prop::Content)
            .map(String::as_str),
        Some("Pocitovo 6°")
    );
    locale.set_locale("en");
    widgets.locale_changed(&locale).unwrap();
    paint(&mut widgets, 1000, 600);
    let tree = widgets.last_tree.as_ref().unwrap();
    assert_eq!(
        first_node_by_class(tree, "weather-condition")
            .unwrap()
            .attributes
            .get(Prop::Content)
            .map(String::as_str),
        Some("Rain")
    );
    assert_eq!(
        first_node_by_class(tree, "weather-feels")
            .unwrap()
            .attributes
            .get(Prop::Content)
            .map(String::as_str),
        Some("Feels 6°")
    );
}

#[test]
fn keyboard_entry_focuses_the_first_tab_stop_with_a_ring() {
    let mut bar = host("glass-bar");
    paint(&mut bar, 1440, 80);
    let first = collect_focus_traversal(bar.last_tree.as_ref().unwrap())
        .first()
        .cloned()
        .expect("the bar has a Tab stop");
    bar.release_focus_for_transfer();
    assert_eq!(bar.focused_key, None);

    bar.receive_keyboard_entry();
    assert_eq!(bar.focused_key.as_deref(), Some(first.as_str()));
    assert_eq!(bar.focus_visible_key.as_deref(), Some(first.as_str()));

    let second = collect_focus_traversal(bar.last_tree.as_ref().unwrap())[1].clone();
    bar.focused_key = Some(second.clone());
    bar.focus_visible_key = None;
    bar.receive_keyboard_entry();
    assert_eq!(
        bar.focused_key.as_deref(),
        Some(second.as_str()),
        "existing focus is kept"
    );
    assert_eq!(bar.focus_visible_key.as_deref(), Some(second.as_str()));
}

#[test]
fn glass_popup_animation_preserves_parent_scene() {
    let theme = theme();
    let extent = SurfaceExtent::unpadded(1920, 100);
    let scale = mesh_core_render::FractionalScale::identity();
    let mut total_parent_recordings = 0;
    for trigger in ["glassCalendar", "glassControls"] {
        let mut component = host("glass-bar");
        component.set_profiling_enabled(true);
        let mut canvas = SurfaceCanvas::Scene(
            mesh_core_render::prepared_scene::SceneCanvas::new(1920, 100).unwrap(),
        );
        component.paint(&theme, extent, &mut canvas, 1.0).unwrap();
        // Finish the bar's own startup keyframes before opening a popup.
        for animation in component.keyframe_animations.values_mut() {
            animation.started_at = Instant::now() - Duration::from_secs(2);
        }
        component.paint(&theme, extent, &mut canvas, 1.0).unwrap();
        component.focused_key = Some(reference(&component, trigger));
        component
            .handle_input(
                &theme,
                1920,
                100,
                ComponentInput::KeyPressed {
                    key: "Enter".into(),
                    modifiers: Default::default(),
                },
            )
            .unwrap();
        component.paint(&theme, extent, &mut canvas, 1.0).unwrap();
        let request = component.child_surface_requests().remove(0);
        component.set_entering_child_keys([request.node_key.clone()].into_iter().collect());
        component.paint(&theme, extent, &mut canvas, 1.0).unwrap();
        component.set_entering_child_keys(Default::default());
        component.paint(&theme, extent, &mut canvas, 1.0).unwrap();
        // Trigger feedback lasts 180 ms; popup motion lasts 420 ms.
        std::thread::sleep(Duration::from_millis(200));
        component.request_paint();
        component.paint(&theme, extent, &mut canvas, 1.0).unwrap();
        component.take_present_damage();
        let SurfaceCanvas::Scene(recording) = &mut canvas else {
            unreachable!()
        };
        let mut previous = recording.snapshot(scale).unwrap();
        let mut child_pixels =
            PixelBuffer::new(request.content_size.0 + 40, request.content_size.1 + 40);
        let mut previous_child = component.child_surface_paint_generation(&request.node_key);
        let mut changed_child_frames = 0;
        let mut parent_recordings = 0;
        component.take_profiling_records();
        for _ in 0..21 {
            component.paint(&theme, extent, &mut canvas, 1.0).unwrap();
            assert!(
                component.take_present_damage().is_empty(),
                "{trigger}: parent damage"
            );
            let SurfaceCanvas::Scene(recording) = &mut canvas else {
                unreachable!()
            };
            let current = recording.snapshot(scale).unwrap();
            parent_recordings +=
                usize::from(!std::ptr::eq(previous.resources(), current.resources()));
            previous = current;
            let child = component.child_surface_paint_generation(&request.node_key);
            changed_child_frames += usize::from(child != previous_child);
            previous_child = child;
        }
        let paint_records = component
            .take_profiling_records()
            .into_iter()
            .filter(|record| record.stage == mesh_core_debug::ProfilingStage::Paint)
            .count();
        assert_eq!(paint_records, parent_recordings);
        component
            .paint_child_surface_raster(&request.node_key, &mut child_pixels, 1.0, (20, 20), false)
            .unwrap();
        assert!(child_pixels.data().iter().any(|byte| *byte != 0));
        assert!(
            changed_child_frames > 0,
            "{trigger}: popup must still animate"
        );
        eprintln!(
            "MESH_PERF trigger={trigger} frames=21 parent_recordings={parent_recordings} changed_child_frames={changed_child_frames}"
        );
        total_parent_recordings += parent_recordings;
        component.request_paint();
        component.paint(&theme, extent, &mut canvas, 1.0).unwrap();
        assert!(!component.take_present_damage().is_empty());
        let SurfaceCanvas::Scene(recording) = &mut canvas else {
            unreachable!()
        };
        assert!(!std::ptr::eq(
            previous.resources(),
            recording.snapshot(scale).unwrap().resources()
        ));
    }
    assert_eq!(
        total_parent_recordings, 0,
        "child-only animation must preserve the parent's complete scene"
    );
}

#[test]
fn dashboard_meter_animation_preserves_layout() {
    let theme = theme();
    let set_motion = |component: &mut FrontendSurfaceComponent, reduced: bool| {
        let mut settings = component.settings.clone();
        Arc::make_mut(&mut settings)
            .set_namespace("shell", serde_json::json!({"motion":{"reduced":reduced}}));
        component.apply_settings(&settings).unwrap();
    };
    let mut component = host("glass-dashboard");
    let extent = SurfaceExtent::unpadded(1920, 1080);
    let mut canvas = SurfaceCanvas::Scene(
        mesh_core_render::prepared_scene::SceneCanvas::new(1920, 1080).unwrap(),
    );
    set_motion(&mut component, true);
    let payload = |value: u32| {
        serde_json::json!({
            "available":true, "cpu":value, "cpu_history":vec![value; 30],
            "memory_used":20, "memory_total":100, "disk_used":20, "disk_total":100,
            "temperature":40, "net_rx":0, "net_tx":0, "uptime":100,
        })
    };
    update(&mut component, "mesh.system", payload(20));
    component.paint(&theme, extent, &mut canvas, 1.0).unwrap();
    set_motion(&mut component, false);
    component.paint(&theme, extent, &mut canvas, 1.0).unwrap();
    update(&mut component, "mesh.system", payload(80));
    component.paint(&theme, extent, &mut canvas, 1.0).unwrap();
    assert!(!component.transitions.is_empty(), "meter must animate");
    component.set_profiling_enabled(true);
    let mut layout_frames = 0;
    for _ in 0..21 {
        component.paint(&theme, extent, &mut canvas, 1.0).unwrap();
        let snapshot = component.take_invalidation_snapshot().unwrap();
        let tree = component.last_tree.as_ref().unwrap();
        assert_eq!(
            first_node_by_class(tree, "meter-cpu")
                .unwrap()
                .layout
                .height,
            92.0
        );
        assert_eq!(
            first_node_by_class(tree, "history-bar")
                .unwrap()
                .layout
                .height,
            54.0
        );
        layout_frames += usize::from(
            snapshot.node_visits["layout_sync"] > 0 || snapshot.node_visits["layout_write"] > 0,
        );
    }
    eprintln!("MESH_PERF dashboard_meter frames=21 layout_frames={layout_frames}");
    assert_eq!(
        layout_frames, 0,
        "meter animation must only change paint transforms"
    );
    set_motion(&mut component, true);
    component.paint(&theme, extent, &mut canvas, 1.0).unwrap();
    let tree = component.last_tree.as_ref().unwrap();
    for (class, expected) in [("meter-cpu", 74.0 / 92.0), ("history-bar", 43.0 / 54.0)] {
        let node = first_node_by_class(tree, class).unwrap();
        assert!(
            (node.computed_style.transform.scale_y - expected).abs() < 0.00001,
            "{class}: {} != {expected}",
            node.computed_style.transform.scale_y
        );
        assert_eq!(
            node.computed_style.transform_origin.y,
            mesh_core_elements::style::TransformOriginValue::Percent(100.0)
        );
    }
}

#[test]
fn dashboard_spectrum_updates_preserve_layout() {
    let theme = theme();
    let mut component = host("glass-dashboard");
    let mut settings = component.settings.clone();
    Arc::make_mut(&mut settings)
        .set_namespace("shell", serde_json::json!({"motion":{"reduced":true}}));
    component.apply_settings(&settings).unwrap();
    let extent = SurfaceExtent::unpadded(1920, 1080);
    let mut canvas = SurfaceCanvas::Scene(
        mesh_core_render::prepared_scene::SceneCanvas::new(1920, 1080).unwrap(),
    );
    update(
        &mut component,
        "mesh.visualizer",
        serde_json::json!({"available":true,"active":true,"bars":vec![0.2;32]}),
    );
    component.paint(&theme, extent, &mut canvas, 1.0).unwrap();
    component.set_profiling_enabled(true);
    let mut layout_frames = 0;
    for index in 0..21 {
        let value = if index % 2 == 0 { 0.8 } else { 0.2 };
        update(
            &mut component,
            "mesh.visualizer",
            serde_json::json!({"available":true,"active":true,"bars":vec![value;32]}),
        );
        component.paint(&theme, extent, &mut canvas, 1.0).unwrap();
        let snapshot = component.take_invalidation_snapshot().unwrap();

        layout_frames += usize::from(
            snapshot.node_visits["layout_sync"] > 0 || snapshot.node_visits["layout_write"] > 0,
        );
    }
    eprintln!("MESH_PERF spectrum updates=21 layout_frames={layout_frames}");
    assert_eq!(layout_frames, 0);
    let bars = first_node_by_class(component.last_tree.as_ref().unwrap(), "spectrum-bars").unwrap();
    assert_eq!(bars.layout.height, 44.0);
    let geometry = mesh_core_elements::ShapeGeometry::from_node(bars).unwrap();
    let mesh_core_elements::ShapeKind::Bars { values, .. } = geometry.kind() else {
        panic!("spectrum is a bars shape");
    };
    assert!(values.iter().all(|value| (value - 0.8).abs() < 0.00001));
}

/// The volume pill: the status pill that steps the volume on wheel input.
/// The network and battery pills share its button classes.
fn volume_chip(tree: &WidgetNode) -> &WidgetNode {
    fn find(node: &WidgetNode) -> Option<&WidgetNode> {
        let classes = node.attributes.get(Prop::Class).map(String::as_str).unwrap_or("");
        let pill = classes.split_whitespace().any(|class| class == "status-chip-btn");
        if pill && node.event_handlers.get("scroll").is_some() {
            return Some(node);
        }
        node.children.iter().find_map(find)
    }
    find(tree).expect("volume status pill")
}

/// The bar's volume chip toggles mute on activation and steps the volume
/// with the arrow keys, as its scroll wheel does.
#[test]
fn glass_bar_volume_chip_steps_volume_with_arrow_keys() {
    let mut component = host("glass-bar");
    update(
        &mut component,
        "mesh.audio",
        serde_json::json!({"available":true,"percent":50,"muted":false}),
    );
    paint(&mut component, 1920, 100);
    let tree = component.last_tree.as_ref().unwrap();
    let chip = volume_chip(tree);
    component.focused_key = chip.mesh_key().map(str::to_owned);
    for (arrow, command) in [
        ("ArrowUp", "volume_up"),
        ("ArrowRight", "volume_up"),
        ("ArrowDown", "volume_down"),
        ("ArrowLeft", "volume_down"),
    ] {
        let requests = component
            .handle_input(
                &theme(),
                1920,
                100,
                ComponentInput::KeyPressed {
                    key: arrow.into(),
                    modifiers: Default::default(),
                },
            )
            .unwrap();
        let calls: Vec<_> = requests.iter().filter_map(service_request_parts).collect();
        assert!(
            calls
                .iter()
                .any(|(service, method, _)| *service == "mesh.audio" && *method == command),
            "{arrow}: {calls:?}"
        );
        paint(&mut component, 1920, 100);
    }
}

#[test]
fn glass_bar_volume_chip_steps_volume_with_wheel_and_touchpad() {
    let mut component = host("glass-bar");
    update(
        &mut component,
        "mesh.audio",
        serde_json::json!({"available":true,"percent":50,"muted":false}),
    );
    paint(&mut component, 1920, 100);
    for touchpad in [false, true] {
        for (dy, command) in [(1.0, "volume_up"), (-1.0, "volume_down")] {
            let chip = volume_chip(component.last_tree.as_ref().unwrap());
            let x = chip.layout.x + chip.layout.width / 2.0;
            let y = chip.layout.y + chip.layout.height / 2.0;
            let input = if touchpad {
                ComponentInput::TwoFingerScroll { x, y, dx: 0.0, dy }
            } else {
                ComponentInput::Scroll { x, y, dx: 0.0, dy }
            };
            let requests = component.handle_input(&theme(), 1920, 100, input).unwrap();
            let calls: Vec<_> = requests.iter().filter_map(service_request_parts).collect();
            assert!(
                calls
                    .iter()
                    .any(|(service, method, _)| *service == "mesh.audio" && *method == command),
                "touchpad={touchpad}, dy={dy}: {calls:?}"
            );
            paint(&mut component, 1920, 100);
        }
    }
}

#[test]
fn glass_control_center_keeps_low_battery_values_in_percent_units() {
    let mut component = host("glass-bar");
    paint(&mut component, 1920, 100);
    press(&mut component, "glassControls", 1920, 100);
    let caption = |component: &FrontendSurfaceComponent| {
        let footer = first_node_by_class(component.last_tree.as_ref().unwrap(), "footer").unwrap();
        first_node_by_class(footer, "caption")
            .unwrap()
            .attributes
            .get(Prop::Content)
            .unwrap()
            .clone()
    };
    // A real battery reports its capacity, so an empty one still reads 0 %.
    for (level, displayed) in [(0.0, 0), (0.5, 1), (1.0, 1), (2.0, 2), (100.0, 100)] {
        update(
            &mut component,
            "mesh.power",
            serde_json::json!({"available":true,"level":level,"charging":false,"energy_full_watt_hours":50.0}),
        );
        paint(&mut component, 1920, 100);
        let label = caption(&component);
        assert!(
            label.starts_with(&format!("{displayed}%")),
            "level={level}: {label}"
        );
    }
    // Without capacity or charge the provider describes no battery at all.
    update(
        &mut component,
        "mesh.power",
        serde_json::json!({"available":true,"level":0.0,"charging":false}),
    );
    paint(&mut component, 1920, 100);
    assert_eq!(caption(&component), "Power unavailable");
}

/// A focused launcher cell scales up and draws the platform focus outline;
/// both must stay inside the results viewport, which clips its content, so
/// the grid keeps five cells per row with an inset for them.
#[test]
fn launcher_cells_leave_room_for_their_focus_outline() {
    let mut component = host("glass-dock");
    let installed: Vec<_> = (0..12)
        .map(|index| {
            serde_json::json!({
                "id": format!("app-{index}"), "name": format!("Application {index}"),
                "icon": "", "pinned": false, "running": false, "focused": false, "windows": 0
            })
        })
        .collect();
    update(
        &mut component,
        "mesh.apps",
        serde_json::json!({"available": true, "installed": installed, "apps": []}),
    );
    paint(&mut component, 1920, 180);
    press(&mut component, "glassLauncher", 1920, 180);
    paint(&mut component, 1920, 180);
    let tree = component.last_tree.as_ref().unwrap();
    let results = first_node_by_class(tree, "results").unwrap().layout;
    let mut cells = Vec::new();
    fn collect(node: &WidgetNode, out: &mut Vec<mesh_core_elements::LayoutRect>) {
        if node
            .attributes
            .get(Prop::Class)
            .is_some_and(|class| class.split_whitespace().any(|part| part == "cell"))
        {
            out.push(node.layout);
        }
        node.children.iter().for_each(|child| collect(child, out));
    }
    collect(tree, &mut cells);
    assert_eq!(cells.len(), 12);
    let first_row = cells.iter().filter(|cell| cell.y == cells[0].y).count();
    assert_eq!(first_row, 5, "five cells per row");
    // 2px outline + 2px offset, plus each side's share of the 1.04 hover scale.
    let reach = 4.0 + cells[0].width * 0.02;
    for cell in &cells {
        assert!(
            cell.x - reach >= results.x
                && cell.x + cell.width + reach <= results.x + results.width
                && cell.y - reach >= results.y,
            "cell {cell:?} leaves no room for its outline in {results:?}"
        );
    }
}

/// Node counts of each shipped glass surface and how many sit under roots that
/// are built but not shown. Run with
/// `cargo test -p mesh-core-frontend-runtime --lib glass_surface_node_survey -- --ignored --nocapture`.
#[test]
#[ignore = "measurement, not a gate"]
fn glass_surface_node_survey() {
    fn size(node: &WidgetNode) -> usize {
        1 + node.children.iter().map(size).sum::<usize>()
    }
    fn is_hidden_root(node: &WidgetNode) -> bool {
        node.attributes.get(Prop::Hidden).is_some_and(|value| value == "true")
            || node.computed_style.display == mesh_core_elements::style::Display::None
            || node.computed_style.visibility != mesh_core_elements::style::Visibility::Visible
    }
    fn closed_overlay_root(node: &WidgetNode) -> bool {
        matches!(node.tag.as_str(), "popover" | "dialog" | "menu" | "sheet")
            && node.attributes.get(Prop::Open).is_none_or(|value| value != "true")
    }
    fn hidden_nodes(node: &WidgetNode, top: &mut Vec<(usize, String)>) -> usize {
        if is_hidden_root(node) || closed_overlay_root(node) {
            let total = size(node);
            top.push((
                total,
                format!(
                    "{} class={:?}",
                    node.tag,
                    node.attributes.get(Prop::Class).map(String::as_str).unwrap_or("")
                ),
            ));
            return total;
        }
        node.children.iter().map(|child| hidden_nodes(child, top)).sum()
    }

    let catalog = GlassCatalog::new();
    let theme = theme();
    for name in GLASS_MODULES {
        let mut component = catalog.mount(name);
        let mut pixels = PixelBuffer::new(1_280, 800);
        let started = std::time::Instant::now();
        if component
            .paint_raster(&theme, SurfaceExtent::unpadded(1_280, 800), &mut pixels, 1.0)
            .is_err()
        {
            println!("SURVEY {name}: paint failed");
            continue;
        }
        let first_paint = started.elapsed().as_secs_f64() * 1e3;
        let tree = component.last_tree.as_ref().unwrap();
        let total = size(tree);
        let mut top = Vec::new();
        let hidden = hidden_nodes(tree, &mut top);
        top.sort_by_key(|(size, _)| std::cmp::Reverse(*size));
        let runtimes = component.runtimes.lock().unwrap().len();
        println!(
            "SURVEY {name}: {total} nodes, {hidden} under hidden or closed roots ({:.0}%), {runtimes} runtimes, first paint {first_paint:.0} ms (debug); largest hidden: {:?}",
            100.0 * hidden as f64 / total.max(1) as f64,
            top.iter().take(3).collect::<Vec<_>>()
        );
    }
}

/// Full-rebuild cost of the glass bar. Run with `--profile profiling`; the
/// component sources compile from disk at run time, so variants of the module
/// can be compared with one binary.
#[test]
#[ignore = "measurement, not a gate"]
fn glass_bar_rebuild_profile() {
    let catalog = GlassCatalog::new();
    let theme = theme();
    let extent = SurfaceExtent::unpadded(1_280, 800);
    let mut component = catalog.mount("glass-bar");
    let mut pixels = PixelBuffer::new(1_280, 800);
    let started = std::time::Instant::now();
    component.paint_raster(&theme, extent, &mut pixels, 1.0).unwrap();
    let first = started.elapsed().as_secs_f64() * 1e3;
    for _ in 0..3 {
        component.paint_raster(&theme, extent, &mut pixels, 1.0).unwrap();
    }
    let nodes = {
        fn size(node: &WidgetNode) -> usize {
            1 + node.children.iter().map(size).sum::<usize>()
        }
        size(component.last_tree.as_ref().unwrap())
    };
    let mut repaint = Vec::new();
    for _ in 0..60 {
        component.invalidate_script_state();
        let started = std::time::Instant::now();
        component.paint_raster(&theme, extent, &mut pixels, 1.0).unwrap();
        repaint.push(started.elapsed().as_secs_f64() * 1e3);
    }
    repaint.sort_by(f64::total_cmp);
    println!(
        "GLASSBAR {nodes} nodes, {} runtimes, first paint {first:.1} ms, full-rebuild repaint ms min {:.2} median {:.2} p90 {:.2}",
        component.runtimes.lock().unwrap().len(),
        repaint[0],
        repaint[repaint.len() / 2],
        repaint[repaint.len() * 9 / 10]
    );
}

/// Showing the dashboard closes its scrim in from the screen edges onto the
/// panel: the scrim is an outline around a panel-shaped hole that shrinks
/// from beyond the screen to the panel's own box, so at rest the screen is
/// shaded evenly right up to the panel's edges. The panel fades in
/// from above.
#[test]
fn glass_dashboard_scrim_closes_in_around_the_panel() {
    let theme = theme();
    let mut component = host("glass-dashboard");
    let extent = SurfaceExtent::unpadded(1920, 1080);
    let mut pixels = PixelBuffer::new(1920, 1080);
    let alpha = |pixels: &PixelBuffer, x: u32, y: u32| pixels.data()[((y * 1920 + x) * 4 + 3) as usize];
    component.paint_raster(&theme, extent, &mut pixels, 1.0).unwrap();
    component.set_surface_exiting(true);
    component.paint_raster(&theme, extent, &mut pixels, 1.0).unwrap();
    component.set_surface_exiting(false);
    component.paint_raster(&theme, extent, &mut pixels, 1.0).unwrap();
    std::thread::sleep(Duration::from_millis(40));
    component.paint_raster(&theme, extent, &mut pixels, 1.0).unwrap();
    let tree = component.last_tree.as_ref().unwrap();
    let dashboard = first_node_by_class(tree, "dashboard").unwrap();
    assert!(dashboard.computed_style.opacity < 1.0, "the panel fades in");
    assert!(dashboard.computed_style.transform.translate_y < 0.0, "from above");
    let iris = first_node_by_class(tree, "iris").unwrap();
    assert_eq!(iris.layout, dashboard.layout, "the hole is the panel's box");
    let scale = iris.computed_style.transform.scale_x;
    assert!(scale > 1.0 && scale < 3.5, "the hole is still closing: {scale}");
    assert_eq!(alpha(&pixels, 960, 4), 0, "the hole still reaches past the top edge");

    std::thread::sleep(Duration::from_millis(500));
    for _ in 0..3 {
        component.paint_raster(&theme, extent, &mut pixels, 1.0).unwrap();
    }
    let tree = component.last_tree.as_ref().unwrap();
    let panel = first_node_by_class(tree, "dashboard").unwrap().layout;
    assert_eq!(first_node_by_class(tree, "dashboard").unwrap().computed_style.opacity, 1.0);
    let (left, top) = (panel.x as u32, panel.y as u32);
    let (right, bottom) = ((panel.x + panel.width) as u32, (panel.y + panel.height) as u32);
    let rest = [
        (4, 4),
        (1915, 1075),
        (960, 4),
        (4, 540),
        (left - 3, top + panel.height as u32 / 2),
        (right + 2, top + panel.height as u32 / 2),
        (left + panel.width as u32 / 2, top - 3),
        (left + panel.width as u32 / 2, bottom + 2),
    ]
    .map(|(x, y)| alpha(&pixels, x, y));
    // `--glass-scrim` is the theme scrim at 30%: it darkens the desktop
    // without hiding it. Beside the panel its drop shadow adds a little.
    assert!((60..=100).contains(&rest[0]), "{rest:?}");
    assert!(rest[..4].iter().all(|&value| value == rest[0]), "{rest:?}");
    assert!(rest[4..].iter().all(|&value| value.abs_diff(rest[0]) <= 8), "{rest:?}");
}

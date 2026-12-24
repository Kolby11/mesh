use super::*;
use crate::component::testing::glass::{GlassCatalog, root, update};

#[test]
fn glass_notification_cue_respects_silent_events_and_installed_sounds() {
    let catalog = GlassCatalog::with_extra_modules(&["glass-notifications"]);
    let mut surface = catalog.mount("glass-notifications");
    let theme = default_theme();
    surface
        .paint_raster(
            &theme,
            SurfaceExtent::unpadded(390, 720),
            &mut PixelBuffer::new(390, 720),
            1.0,
        )
        .unwrap();
    for (cue, silent, expected) in [
        ("notification", false, 1),
        ("notification", true, 0),
        ("confirm", false, 0),
    ] {
        update(
            &mut surface,
            "mesh.sounds",
            serde_json::json!({"available":true, "cues":[cue]}),
        );
        let mut requests = surface
            .handle_service_event(&ServiceEvent::InterfaceEvent {
                service: "mesh.notifications".into(),
                source_module: "@test/glass-services".into(),
                name: "PopupShown".into(),
                payload: serde_json::json!({"id":1, "silent":silent}),
            })
            .unwrap();
        requests.extend(surface.settle_effects_offscreen().unwrap());
        let plays = requests.iter().filter(|request| matches!(request,
            CoreRequest::ServiceCall { interface, command, payload, .. }
            if interface == "mesh.sounds" && command == "play" && payload["cue"] == "notification"
        )).count();
        assert_eq!(plays, expected, "{requests:?}");
    }
}

#[test]
fn observatory_renders_live_readings_and_localized_instrument_labels() {
    fn card<'a>(node: &'a WidgetNode, heading: &str) -> Option<&'a WidgetNode> {
        if node.children.iter().any(|child| {
            child
                .attributes
                .get(Prop::Content)
                .is_some_and(|text| text == heading)
        }) {
            return Some(node);
        }
        node.children.iter().find_map(|child| card(child, heading))
    }
    fn forecast(node: &WidgetNode) -> Option<&WidgetNode> {
        card(node, "Daily forecast")
    }
    // Card and step-button layout rects at the full width; the surface
    // returns to the narrow width the clicks use.
    fn transfer_layout(
        surface: &mut FrontendSurfaceComponent,
        theme: &mesh_core_theme::Theme,
    ) -> ((f32, f32, f32, f32), Vec<(f32, f32, f32, f32)>) {
        let paint = |surface: &mut FrontendSurfaceComponent, width| {
            surface.surface_size_changed(width, 720);
            surface
                .paint_raster(
                    theme,
                    SurfaceExtent::unpadded(width, 720),
                    &mut PixelBuffer::new(width, 720),
                    1.0,
                )
                .unwrap();
        };
        paint(surface, 1280);
        let tree = surface.last_tree.as_ref().unwrap();
        let bounds = |node: &WidgetNode| {
            let rect = node.layout;
            (rect.x, rect.y, rect.x + rect.width, rect.y + rect.height)
        };
        let card = bounds(card(tree, "Network transfer").unwrap());
        let steps = ["previousTransferSample", "nextTransferSample"]
            .into_iter()
            .filter_map(|step| first_node_with_ref(tree, step))
            .map(bounds)
            .collect();
        paint(surface, 390);
        (card, steps)
    }

    // Calendar progress can show the same percentage as humidity.
    let forecast_text = |surface: &FrontendSurfaceComponent| {
        let card = forecast(surface.last_tree.as_ref().unwrap()).expect("forecast card");
        let mut labels = Vec::new();
        crate::component::testing::collect_text_content(card, &mut labels);
        labels
    };
    let catalog = GlassCatalog::with_extra_modules(&["observatory-instruments"]);
    let mut surface = catalog.mount("observatory-instruments");
    let theme = shipped_theme_file("observatory", "theme.css");
    update(
        &mut surface,
        "mesh.weather",
        serde_json::json!({"available":true,"location":"Bratislava","low":0,"high":19,"unit":"C","humidity":40,"uv_max":3.5}),
    );
    update(
        &mut surface,
        "mesh.system",
        serde_json::json!({"available":true,"cpu":14,"cpu_history":[2,8,14],"net_rx":2048,"net_tx":420,"net_history":[{"uptime":4.75,"rx":4096,"tx":900},{"uptime":12,"rx":2048,"tx":420}]}),
    );
    update(
        &mut surface,
        "mesh.power",
        serde_json::json!({"available":true,"level":56,"charging":true,"time_to_full_minutes":95}),
    );
    for width in [1280, 390] {
        let mut pixels = PixelBuffer::new(width, 720);
        surface.surface_size_changed(width, 720);
        surface
            .paint_raster(
                &theme,
                SurfaceExtent::unpadded(width, 720),
                &mut pixels,
                1.0,
            )
            .unwrap();
        let readings = forecast_text(&surface);
        for expected in ["40%", "3.5"] {
            assert!(
                readings.iter().any(|label| label == expected),
                "{readings:?}"
            );
        }
        let text = rendered_text(&surface);
        for expected in [
            "Processor history",
            "Time elapsed",
            "Daily forecast",
            "Power reserve",
            "56%",
            "1 h 35 min until full",
            "Network transfer",
            "2.0 KiB/s",
            "420 B/s",
            "Peak · 4.0 KiB/s",
            "Peak · 900 B/s",
            "Bratislava",
            "0°C",
            "19°C",
            "Lunar almanac",
        ] {
            assert!(
                text.iter().any(|label| label == expected),
                "{expected} missing from {text:?}"
            );
        }
    }

    let (running, _) = transfer_layout(&mut surface, &theme);
    click_on_narrow_surface(&mut surface, &theme, "toggleTransferHistory");
    let paused = rendered_text(&surface);
    for expected in ["Resume", "Sample 2 of 2", "End of capture"] {
        assert!(paused.iter().any(|label| label == expected), "{paused:?}");
    }
    // The paused controls stay inside the card, and pausing adds one row
    // rather than a row per rate.
    let (card, steps) = transfer_layout(&mut surface, &theme);
    assert_eq!(steps.len(), 2);
    for (left, _, right, _) in steps {
        assert!(
            left >= card.0 && right <= card.2,
            "step {left}..{right} outside card {}..{}",
            card.0,
            card.2
        );
    }
    let growth = (card.3 - card.1) - (running.3 - running.1);
    assert!(growth <= 60.0, "paused card grew by {growth}px");

    click_on_narrow_surface(&mut surface, &theme, "previousTransferSample");
    let inspected = rendered_text(&surface);
    for expected in ["Sample 1 of 2", "7.25 s before end", "4.0 KiB/s", "900 B/s"] {
        assert!(
            inspected.iter().any(|label| label == expected),
            "{inspected:?}"
        );
    }
    click_on_narrow_surface(&mut surface, &theme, "nextTransferSample");
    assert!(
        rendered_text(&surface)
            .iter()
            .any(|label| label == "420 B/s")
    );
    click_on_narrow_surface(&mut surface, &theme, "showTransferBits");
    let rates = rendered_text(&surface);
    assert!(rates.iter().any(|label| label == "16.4 kbit/s"));
    assert!(rates.iter().any(|label| label == "3.4 kbit/s"));
    assert!(rates.iter().any(|label| label == "Peak · 32.8 kbit/s"));
    click_on_narrow_surface(&mut surface, &theme, "showTransferBytes");
    assert!(
        rendered_text(&surface)
            .iter()
            .any(|label| label == "420 B/s")
    );

    update(
        &mut surface,
        "mesh.system",
        serde_json::json!({"available":true,"net_rx":8192,"net_tx":0,"net_history":[{"uptime":14,"rx":8192,"tx":0}]}),
    );
    surface
        .paint_raster(
            &theme,
            SurfaceExtent::unpadded(390, 720),
            &mut PixelBuffer::new(390, 720),
            1.0,
        )
        .unwrap();
    let held = rendered_text(&surface);
    assert!(held.iter().any(|label| label == "2.0 KiB/s"), "{held:?}");
    assert!(!held.iter().any(|label| label == "8.0 KiB/s"), "{held:?}");
    assert!(held.iter().any(|label| label == "Peak · 4.0 KiB/s"));
    click_on_narrow_surface(&mut surface, &theme, "toggleTransferHistory");
    let resumed = rendered_text(&surface);
    for expected in ["8.0 KiB/s", "Peak · 8.0 KiB/s"] {
        assert!(resumed.iter().any(|label| label == expected), "{resumed:?}");
    }

    update(
        &mut surface,
        "mesh.weather",
        serde_json::json!({"available": false}),
    );
    surface
        .paint_raster(
            &theme,
            SurfaceExtent::unpadded(390, 720),
            &mut PixelBuffer::new(390, 720),
            1.0,
        )
        .unwrap();
    let text = forecast_text(&surface);
    assert!(text.iter().any(|label| label == "Unavailable"));
    for stale in ["Bratislava", "0°C", "19°C", "40%", "3.5"] {
        assert!(
            !text.iter().any(|label| label == stale),
            "{stale} remained after disconnect"
        );
    }

    let date = |component: &FrontendSurfaceComponent| {
        rendered_text(component)
            .into_iter()
            .find(|label| label.len() == 10 && label.as_bytes()[4] == b'-')
            .expect("almanac date")
    };
    let before = date(&surface);
    click_on_narrow_surface(&mut surface, &theme, "nextLunarDay");
    assert!(date(&surface) > before);
}

#[test]
fn observatory_toolbar_buttons_show_their_tooltips() {
    let catalog = GlassCatalog::with_extra_modules(&["observatory-instruments"]);
    let mut surface = catalog.mount("observatory-instruments");
    let theme = default_theme();
    surface.surface_size_changed(1280, 720);
    surface
        .paint_raster(
            &theme,
            SurfaceExtent::unpadded(1280, 720),
            &mut PixelBuffer::new(1280, 720),
            1.0,
        )
        .unwrap();
    for (reference, expected) in [("settingsTool", "Settings"), ("profileButton", "Preset")] {
        let tree = surface.last_tree.as_ref().unwrap();
        let node = first_node_with_ref(tree, reference).unwrap();
        let (left, top, right, bottom) =
            find_node_bounds_by_key(tree, node.mesh_key().unwrap(), 0.0, 0.0).unwrap();
        surface
            .handle_input(
                &theme,
                1280,
                720,
                ComponentInput::PointerMove {
                    x: (left + right) / 2.0,
                    y: (top + bottom) / 2.0,
                },
            )
            .unwrap();
        let text = surface
            .hovered_tooltip
            .as_ref()
            .map(|(_, text)| text.clone());
        assert!(
            text.as_deref()
                .is_some_and(|text| text.starts_with(expected)),
            "{reference}: {text:?}"
        );
    }
}

fn click_on_narrow_surface(
    surface: &mut FrontendSurfaceComponent,
    theme: &mesh_core_theme::Theme,
    reference: &str,
) {
    let tree = surface.last_tree.as_ref().unwrap();
    let next = first_node_with_ref(tree, reference).unwrap();
    let (left, top, right, bottom) =
        find_node_bounds_by_key(tree, next.mesh_key().unwrap(), 0.0, 0.0).unwrap();
    for pressed in [true, false] {
        surface
            .handle_input(
                theme,
                390,
                720,
                ComponentInput::PointerButton {
                    button: mesh_core_wayland::PRIMARY_POINTER_BUTTON,
                    x: (left + right) / 2.0,
                    y: (top + bottom) / 2.0,
                    pressed,
                },
            )
            .unwrap();
    }
    let mut pixels = PixelBuffer::new(390, 720);
    surface
        .paint_raster(theme, SurfaceExtent::unpadded(390, 720), &mut pixels, 1.0)
        .unwrap();
}

#[test]
fn showcase_workspaces_mount_their_localized_controls() {
    // (profile, module, view prop, texts the surface must show)
    let cases: &[(&str, &str, Option<&str>, &[&str])] = &[
        (
            "switchyard",
            "switchyard-workspace",
            Some("map"),
            &["NETWORK MAP", "Workspace line", "Signal branch", "Departure board"],
        ),
        (
            "switchyard",
            "switchyard-workspace",
            Some("line"),
            &["CENTRAL", "HARBOUR", "NET", "SND", "PWR", "MSG", "64%", "No messages on this line."],
        ),
        (
            "switchyard",
            "switchyard-workspace",
            Some("board"),
            &["DEPARTURES", "LOCAL TIME", "DESTINATION", "DEPARTING", "via Studio session", "STUDIO", "ON TIME", "72%", "34%"],
        ),
        (
            "workbench",
            "workbench-workspace",
            None,
            &["SHOP TIME", "WI-FI", "Studio", "RADIO", "Night train", "VOLUME 64%", "To do", "BATTERY 72%"],
        ),
        (
            "workbench",
            "workbench-shelf",
            None,
            &["TOOLS", "72%", "64%", "BREAKER", "Shut down"],
        ),
        (
            "kiln",
            "kiln-workspace",
            Some("studio"),
            &["STUDIO WALL", "FIRING", "% CPU", "% RAM", "OUTSIDE", "19°C", "Clear sky", "ON THE WHEEL", "Night train"],
        ),
        (
            "kiln",
            "kiln-workspace",
            Some("shelf"),
            &["Volume", "64%", "Mute", "The shelf is quiet.", "End the session"],
        ),
        (
            "phosphor",
            "phosphor-workspace",
            None,
            &["INSTRUMENT LAB", "Epoch decoder", "Owner permissions", "U+03BB"],
        ),
        ("sorbet", "sorbet-workspace", Some("desk"), &[]),
        (
            "sorbet",
            "sorbet-workspace",
            Some("bubbles"),
            &["Night train", "Studio session", "space", "Battery 72%", "Nothing new — enjoy!", "Take a break"],
        ),
        ("meridian", "meridian-ribbon", None, &["Settings"]),
        (
            "ledger",
            "ledger-workspace",
            None,
            &["LEDGER", "PARTICULARS", "Discharging", "Processor load", "of 16 GB", "Balance carried down", "APPS"],
        ),
        (
            "pocket",
            "pocket-workspace",
            Some("home"),
            &["72%", "Studio", "Night train · Studio session", "Use the handle at the right edge to show or tuck away the controls"],
        ),
        (
            "pocket",
            "pocket-workspace",
            Some("shade"),
            &["Studio", "Bluetooth", "Quiet", "Night light", "Night train", "You're all caught up"],
        ),
        (
            "draftboard",
            "draftboard-workspace",
            None,
            &["Scale ruler", "Trim allowance", "Pitch gauge"],
        ),
        (
            "spool",
            "spool-strip",
            None,
            &["REEL TIME", "BAT 72%", "SCENE · TAKE", "NOW SHOWING", "Night train", "Studio session"],
        ),
        (
            "meridian",
            "meridian-console",
            None,
            &["Workspaces", "Playback", "Energy"],
        ),
    ];
    // Panels from before the per-profile redesigns, kept by profiles that
    // still use them: a profile switcher and a bounded surface area.
    let paneled = |module: &str| {
        matches!(module, "meridian-ribbon" | "meridian-console" | "draftboard-workspace")
    };
    let mut modules: Vec<_> = cases.iter().map(|(_, module, _, _)| *module).collect();
    modules.push("app-launcher");
    modules.sort_unstable();
    modules.dedup();
    let catalog = GlassCatalog::with_extra_modules(&modules);
    for &(id, module, view, expected) in cases {
        let mut surface = catalog.mount(module);
        use serde_json::json;
        if let Some(view) = view {
            let mut settings = surface.settings.clone();
            Arc::make_mut(&mut settings).set_namespace(
                &format!("@mesh/{module}"),
                json!({"props":{"global":{"view":view}}}),
            );
            surface.apply_settings(&settings).unwrap();
        }
        match id {
            "meridian" => {
                if module == "meridian-console" {
                    let workspaces = (1..=24)
                        .map(|id| json!({"id":id, "name":id.to_string(), "windows":3}))
                        .collect::<Vec<_>>();
                    update(
                        &mut surface,
                        "mesh.wm",
                        json!({"available":true, "workspaces":workspaces, "active_workspace":1}),
                    );
                }
                update(
                    &mut surface,
                    "mesh.apps",
                    crate::component::testing::glass::glass_apps_payload(32, 32),
                );
                update(
                    &mut surface,
                    "mesh.power",
                    json!({"available":true,"level":72,"health_percent":94}),
                );
            }
            "draftboard" => {}
            _ => showcase_feed(&mut surface),
        }
        let theme = if paneled(module) {
            shipped_theme_file(id, "theme.css")
        } else {
            profile_theme(id, "theme.css", &[module])
        };
        let resources = mesh_core_render::ResourcePaintConsumer::default();
        let _resource_scope = resources.enter();
        for width in [1280, 640, 390] {
            let pixels = paint_settled(&mut surface, &theme, width, 720);
            assert!(
                pixels.data().chunks_exact(4).any(|p| p[3] != 0),
                "{module} rendered an empty surface"
            );
            let tree = surface.last_tree.as_ref().unwrap();
            let node = |token| {
                crate::component::testing::first_node_with_class_token(tree, token)
                    .unwrap_or_else(|| panic!("{module}: missing {token}"))
            };
            if module == "meridian-console" {
                assert!(node("deck-scroll").resolved_scroll_metrics().max_y > 0.0);
                let energy = node("energy").layout;
                assert!(energy.y + energy.height <= 720.0);
            } else if paneled(module) {
                let profile = node("profile").layout;
                assert!(profile.x + profile.width <= width as f32, "{module} {width}");
                if module == "meridian-ribbon" {
                    let tasks = node("task-scroll");
                    assert!(tasks.resolved_scroll_metrics().max_x > 0.0);
                    assert!(tasks.layout.width > 0.0);
                    assert!(tasks.layout.x + tasks.layout.width <= node("settings").layout.x);
                } else {
                    let panel = &node("surface-area").children[0];
                    assert!(panel.layout.height <= 720.0, "{module} {width}");
                    if width == 390 && id == "draftboard" {
                        assert!(panel.resolved_scroll_metrics().max_y > 0.0, "{module}");
                    }
                }
            }
            let labels = rendered_text(&surface);
            for heading in expected {
                assert!(
                    labels.iter().any(|label| label.contains(heading)),
                    "{module}: missing {heading} in {labels:?}"
                );
            }
            if view == Some("desk") {
                let greetings = ["Good morning!", "Good afternoon!", "Good evening!", "Sweet dreams!"];
                assert!(
                    labels.iter().any(|label| greetings.contains(&label.as_str())),
                    "{module}: no greeting in {labels:?}"
                );
            }
        }
        if id == "phosphor" {
            click_on_narrow_surface(&mut surface, &theme, "toggleUrlTool");
            click_on_narrow_surface(&mut surface, &theme, "urlInput");
            surface
                .handle_input(
                    &theme,
                    390,
                    720,
                    ComponentInput::TextInput {
                        text: "a+b %2F".into(),
                    },
                )
                .unwrap();
            let mut pixels = PixelBuffer::new(390, 720);
            surface
                .paint_raster(&theme, SurfaceExtent::unpadded(390, 720), &mut pixels, 1.0)
                .unwrap();
            assert!(rendered_text(&surface).contains(&"a%2Bb%20%252F".to_owned()));
            click_on_narrow_surface(&mut surface, &theme, "urlDecode");
            assert!(rendered_text(&surface).contains(&"a+b /".to_owned()));
        }
        if id == "draftboard" {
            click_on_narrow_surface(&mut surface, &theme, "toggleAssetSizing");
            click_on_narrow_surface(&mut surface, &theme, "assetScale125");
            assert!(rendered_text(&surface).contains(&"400 × 225".to_owned()));
            click_on_narrow_surface(&mut surface, &theme, "toggleAssetSizing");
            click_on_narrow_surface(&mut surface, &theme, "fitByHeight");
            click_on_narrow_surface(&mut surface, &theme, "fitLength");
            for input in [
                ComponentInput::KeyPressed {
                    key: "a".into(),
                    modifiers: KeyModifiers {
                        ctrl: true,
                        ..Default::default()
                    },
                },
                ComponentInput::TextInput {
                    text: "1080".into(),
                },
            ] {
                surface.handle_input(&theme, 390, 720, input).unwrap();
            }
            click_on_narrow_surface(&mut surface, &theme, "nextAspect");
            let labels = rendered_text(&surface);
            assert!(
                labels.iter().any(|label| label == "1440 × 1080"),
                "{labels:?}"
            );
            click_on_narrow_surface(&mut surface, &theme, "toggleContrastProof");
            let labels = rendered_text(&surface);
            assert!(
                labels.iter().any(|label| label == "Aa · 012345"),
                "{labels:?}"
            );
            assert!(
                labels
                    .iter()
                    .any(|label| label == "AA · Normal and large text"),
                "{labels:?}"
            );
            click_on_narrow_surface(&mut surface, &theme, "toggleContrastProof");
            assert!(
                rendered_text(&surface)
                    .iter()
                    .any(|label| label == "Pitch gauge")
            );
        }
        // The film strip's reel and the workbench radio drive the player.
        let transport: &[(&str, &str)] = match module {
            "spool-strip" => &[("Previous track", "previous"), ("Stop the reel", "play_pause"), ("Next track", "next")],
            "workbench-workspace" => &[("Previous track", "previous"), ("Pause", "play_pause"), ("Next track", "next")],
            _ => &[],
        };
        if !transport.is_empty() {
            let tree = surface.last_tree.take().unwrap();
            for &(label, method) in transport {
                let key = crate::component::testing::first_node_with_attr_prefix(&tree, "aria-label", label)
                    .filter(|node| node.tag == "button")
                    .unwrap_or_else(|| panic!("{module}: {label} button"))
                    .mesh_key()
                    .unwrap();
                let requests = surface.call_node_handler(&tree, key, "click", &[]).unwrap();
                assert!(
                    requests.iter().any(|request| matches!(request,
                        CoreRequest::ServiceCall { interface, command, .. }
                        if interface == "mesh.media" && command == method
                    )),
                    "{module} {label}: {requests:?}"
                );
            }
            surface.last_tree = Some(tree);
        }
    }
}

fn remount(surface: &mut FrontendSurfaceComponent, id: &str) {
    surface.unmount().unwrap();
    surface
        .mount(ComponentContext {
            component_id: id.into(),
            surface_id: id.into(),
            diagnostics: Diagnostics::new(id),
        })
        .unwrap();
}

/// Paints at the size the profile's surfaces use, until transitions settle.
fn paint_settled(
    surface: &mut FrontendSurfaceComponent,
    theme: &mesh_core_theme::Theme,
    width: u32,
    height: u32,
) -> PixelBuffer {
    surface.surface_size_changed(width, height);
    let mut pixels = PixelBuffer::new(width, height);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        surface
            .paint_raster(theme, SurfaceExtent::unpadded(width, height), &mut pixels, 1.0)
            .unwrap();
        if !surface.wants_render() || std::time::Instant::now() > deadline {
            return pixels;
        }
        std::thread::sleep(std::time::Duration::from_millis(16));
    }
}

fn click_node(
    surface: &mut FrontendSurfaceComponent,
    theme: &mesh_core_theme::Theme,
    (width, height): (u32, u32),
    find: impl Fn(&WidgetNode) -> Option<&WidgetNode>,
) -> Vec<CoreRequest> {
    let mut requests = Vec::new();
    let tree = surface.last_tree.as_ref().unwrap();
    let node = find(tree).expect("click target");
    let (left, top, right, bottom) =
        find_node_bounds_by_key(tree, node.mesh_key().unwrap(), 0.0, 0.0).unwrap();
    for pressed in [true, false] {
        let input = ComponentInput::PointerButton {
            button: mesh_core_wayland::PRIMARY_POINTER_BUTTON,
            x: (left + right) / 2.0,
            y: (top + bottom) / 2.0,
            pressed,
        };
        requests.extend(surface.handle_input(theme, width, height, input).unwrap());
    }
    paint_settled(surface, theme, width, height);
    requests
}

/// Focuses the field with `reference`, types `text` and submits it with Enter.
fn submit_text(
    surface: &mut FrontendSurfaceComponent,
    theme: &mesh_core_theme::Theme,
    size: (u32, u32),
    reference: &str,
    text: &str,
) -> Vec<CoreRequest> {
    let mut requests =
        click_node(surface, theme, size, |tree| first_node_with_ref(tree, reference));
    for input in [
        ComponentInput::TextInput { text: text.into() },
        ComponentInput::KeyPressed {
            key: "Enter".into(),
            modifiers: Default::default(),
        },
    ] {
        requests.extend(surface.handle_input(theme, size.0, size.1, input).unwrap());
    }
    // The drafting table clears the field from a zero-delay task after Enter.
    surface.tick().unwrap();
    paint_settled(surface, theme, size.0, size.1);
    requests
}

/// Starts the shipped task provider the way a shell session does, returning it
/// with the state it published.
fn start_task_provider() -> (mesh_core_scripting::BackendScriptContext, serde_json::Value) {
    let interface: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root().join("modules/interfaces/tasks/module.json")).unwrap(),
    )
    .unwrap();
    let contract = mesh_core_service::contract::parse_interface_contract(
        "mesh.tasks",
        "1.0",
        &interface["mesh"]["interface"]["contract"],
    )
    .unwrap();
    let mut provider = mesh_core_scripting::BackendScriptContext::new_with_settings_and_capabilities(
        "@mesh/local-tasks",
        serde_json::json!({}),
        CapabilitySet::default(),
    );
    provider.set_command_registry(
        mesh_core_scripting::BackendCommandRegistry::from_contract(&contract),
    );
    provider
        .load_script(
            &std::fs::read_to_string(root().join("modules/backend/local-tasks/src/main.luau"))
                .unwrap(),
        )
        .unwrap();
    let state = provider.call_init().unwrap().unwrap().into_payload();
    (provider, state)
}

/// Runs the surface's `mesh.tasks` calls in the provider and delivers each
/// state it publishes back to the surface. Returns the commands that ran.
fn run_task_calls(
    surface: &mut FrontendSurfaceComponent,
    provider: &mut mesh_core_scripting::BackendScriptContext,
    requests: Vec<CoreRequest>,
) -> Vec<String> {
    let mut commands = Vec::new();
    for request in requests {
        let CoreRequest::ServiceCall { interface, command, payload, .. } = request else {
            continue;
        };
        assert_eq!(interface, "mesh.tasks");
        let mesh_core_scripting::BackendCommandRun::Finished(outcome) =
            provider.run_command_with_result(&command, &payload).unwrap()
        else {
            panic!("{command} suspended");
        };
        assert_eq!(outcome.result["ok"], true, "{command}: {outcome:?}");
        update(surface, "mesh.tasks", outcome.state.unwrap().into_payload());
        commands.push(command);
    }
    commands
}

/// The paper page's agenda is the task service's list, so a new session, with
/// both the page and the shipped provider started again, restores the items
/// and their done state, and clearing finished items sticks.
#[test]
fn paper_agenda_restores_and_clears_finished_items_across_mounts() {
    const SIZE: (u32, u32) = (1280, 720);
    const CHILD: &str = "MESH_PAPER_AGENDA_CHILD";
    // The provider stores its list below `XDG_STATE_HOME`. A child process
    // gives it a directory of its own instead of the user's.
    if std::env::var_os(CHILD).is_none() {
        let state = tempfile::tempdir().unwrap();
        let (_, module) = module_path!().split_once("::").unwrap();
        let test = "paper_agenda_restores_and_clears_finished_items_across_mounts";
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &format!("{module}::{test}"), "--nocapture"])
            .env(CHILD, "1")
            .env("XDG_STATE_HOME", state.path())
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && log.contains("1 passed"),
            "{log}{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    let catalog = GlassCatalog::with_extra_modules(&["paper-page"]);
    let mut surface = catalog.mount("paper-page");
    let theme = profile_theme("paper", "theme.css", &["paper-page"]);
    let (mut provider, state) = start_task_provider();
    update(&mut surface, "mesh.tasks", state);
    paint_settled(&mut surface, &theme, SIZE.0, SIZE.1);
    assert!(rendered_text(&surface).contains(&"Nothing written down yet.".to_owned()));
    for item in ["Water the plants", "Post the letter"] {
        let requests = submit_text(&mut surface, &theme, SIZE, "agendaInput", item);
        assert_eq!(run_task_calls(&mut surface, &mut provider, requests), ["add"]);
        paint_settled(&mut surface, &theme, SIZE.0, SIZE.1);
    }
    fn watering_check(tree: &WidgetNode) -> Option<&WidgetNode> {
        crate::component::testing::first_node_with_attr_prefix(tree, "aria-label", "Water the plants")
            .filter(|node| node.attributes.get(Prop::Class).is_some_and(|class| class.contains("pp-check")))
    }
    let requests = click_node(&mut surface, &theme, SIZE, watering_check);
    assert_eq!(run_task_calls(&mut surface, &mut provider, requests), ["toggle"]);

    let next_session = |surface: &mut FrontendSurfaceComponent, provider| {
        drop::<mesh_core_scripting::BackendScriptContext>(provider);
        remount(surface, "@mesh/paper-page");
        let (provider, state) = start_task_provider();
        update(surface, "mesh.tasks", state);
        paint_settled(surface, &theme, SIZE.0, SIZE.1);
        provider
    };
    provider = next_session(&mut surface, provider);
    let labels = rendered_text(&surface);
    for expected in ["Water the plants", "Post the letter", "1 open"] {
        assert!(labels.iter().any(|label| label == expected), "{expected}: {labels:?}");
    }
    let tree = surface.last_tree.as_ref().unwrap();
    let done = watering_check(tree).unwrap();
    assert_eq!(done.attributes.get_by_name("aria-checked").map(String::as_str), Some("true"));
    let requests =
        click_node(&mut surface, &theme, SIZE, |tree| first_node_by_class(tree, "pp-link"));
    assert_eq!(run_task_calls(&mut surface, &mut provider, requests), ["clear_done"]);

    let _provider = next_session(&mut surface, provider);
    let labels = rendered_text(&surface);
    assert!(!labels.contains(&"Water the plants".to_owned()), "{labels:?}");
    assert!(labels.contains(&"Post the letter".to_owned()), "{labels:?}");
}

/// The drafting table's own notes live in module storage: a remount restores
/// them newest first, and a removed note stays removed.
#[test]
fn draftboard_notes_restore_and_stay_removed_across_mounts() {
    // The pinned card sits at the right of a desktop-sized table.
    const SIZE: (u32, u32) = (1920, 1080);
    let catalog = GlassCatalog::with_extra_modules(&["draftboard-table", "app-launcher"]);
    let mut surface = catalog.mount("draftboard-table");
    let theme = profile_theme("draftboard", "theme.css", &["draftboard-table"]);
    paint_settled(&mut surface, &theme, SIZE.0, SIZE.1);
    for note in ["Check the gutter", "Order more vellum"] {
        submit_text(&mut surface, &theme, SIZE, "dbJot", note);
    }
    let notes = |surface: &FrontendSurfaceComponent| {
        let mut texts = Vec::new();
        let mut rows = Vec::new();
        collect_class_token_nodes(
            surface.last_tree.as_ref().unwrap(),
            "db-jot-text",
            &mut rows,
        );
        for row in rows {
            collect_text_content(row, &mut texts);
        }
        texts
    };
    remount(&mut surface, "@mesh/draftboard-table");
    paint_settled(&mut surface, &theme, SIZE.0, SIZE.1);
    assert_eq!(notes(&surface), ["Order more vellum", "Check the gutter"]);
    click_node(&mut surface, &theme, SIZE, |tree| {
        crate::component::testing::first_node_with_attr_prefix(tree, "aria-label", "Remove this note")
    });
    remount(&mut surface, "@mesh/draftboard-table");
    paint_settled(&mut surface, &theme, SIZE.0, SIZE.1);
    assert_eq!(notes(&surface), ["Check the gutter"]);
}

#[test]
fn profile_filter_matches_names_and_ids_and_bounds_the_list() {
    let catalog = GlassCatalog::new();
    let mut surface = catalog.mount("profile-menu");
    update(
        &mut surface,
        "mesh.packages",
        serde_json::json!({
            "active_profile":"paper",
            "profiles":["paper","pocket","spool","switchyard","ledger","workbench","liquid-glass","phosphor"],
            "profile_details": {
                "liquid-glass": {"composition":"@mesh/liquid-glass-desktop","theme_label":"Nord"}
            }
        }),
    );
    let theme = default_theme();
    let mut pixels = PixelBuffer::new(390, 720);
    let mut paint = |surface: &mut FrontendSurfaceComponent| {
        surface
            .paint_raster(&theme, SurfaceExtent::unpadded(390, 720), &mut pixels, 1.0)
            .unwrap();
    };
    paint(&mut surface);
    assert!(runtime_bool(&surface, "searchable"));
    assert_eq!(
        runtime_value(&surface, "list_style").unwrap(),
        "height: 324px;"
    );
    for query in ["GLASS", "liquid-g", "liquid glass", "nord", "shelf nord"] {
        surface
            .call_namespaced_handler("onFilter", &[query.into()])
            .unwrap();
        paint(&mut surface);
        let rows = runtime_value(&surface, "profiles").unwrap();
        assert_eq!(rows.as_array().unwrap().len(), 1);
        assert_eq!(rows[0]["id"], "liquid-glass");
    }
    surface
        .call_namespaced_handler("onFilter", &["no match".into()])
        .unwrap();
    paint(&mut surface);
    assert!(runtime_bool(&surface, "empty"));
}

fn profile_theme(id: &str, file: &str, modules: &[&str]) -> mesh_core_theme::Theme {
    use mesh_core_theme::{ThemeModule, ThemeModuleLayer};
    let pack = shipped_theme_file(id, file);
    let read = |dir: PathBuf| -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(dir.join("module.json")).unwrap()).unwrap()
    };
    let mut layers = Vec::new();
    let mut libraries = Vec::new();
    for module in modules {
        let json = read(root().join("modules/frontend").join(module));
        let families: Vec<String> = json["mesh"]["uses"]["modules"]
            .as_object()
            .into_iter()
            .flat_map(|uses| uses.keys())
            .filter(|name| root().join("modules/libraries").join(name.trim_start_matches("@mesh/")).is_dir())
            .cloned()
            .collect();
        for library in &families {
            if !libraries.contains(library) {
                libraries.push(library.clone());
                let lib = read(root().join("modules/libraries").join(library.trim_start_matches("@mesh/")));
                layers.insert(0, ThemeModuleLayer {
                    module_id: library.clone(),
                    module: lib["mesh"].get("theme").map(|t| serde_json::from_value::<ThemeModule>(t.clone()).unwrap()).unwrap_or_default(),
                    families: Vec::new(),
                });
            }
        }
        layers.push(ThemeModuleLayer {
            module_id: format!("@mesh/{module}"),
            module: json["mesh"].get("theme").map(|t| serde_json::from_value::<ThemeModule>(t.clone()).unwrap()).unwrap_or_default(),
            families,
        });
    }
    mesh_core_theme::Theme::compose_layers(&default_theme(), &pack, &format!("@mesh/{id}"), "dark", layers, &std::collections::HashMap::new()).unwrap()
}

/// The live readings every redesigned showcase surface reads.
fn showcase_feed(surface: &mut FrontendSurfaceComponent) {
    use serde_json::json;
    for (service, payload) in [
        ("mesh.wm", json!({"available":true,"active_workspace":2,"workspaces":[{"id":1,"name":"1","windows":2},{"id":2,"name":"2","windows":1},{"id":4,"name":"4","windows":3}]})),
        ("mesh.network", json!({"available":true,"connectivity":"full","kind":"wifi","wifi_enabled":true,"ssid":"Studio","signal":78,"interface_name":"wlan0","networks":[]})),
        ("mesh.power", json!({"available":true,"level":72,"charging":false,"energy_full_watt_hours":50.0})),
        ("mesh.system", json!({"available":true,"cpu":34,"memory_used":6442450944_u64,"memory_total":17179869184_u64,"uptime":9330})),
        ("mesh.weather", json!({"available":true,"location":"Bratislava","temperature":19,"feels_like":18,"unit":"C","condition":"clear","is_day":true})),
        ("mesh.media", json!({"available":true,"playback_state":"playing","player":"Music","title":"Night train","artist":"Studio session","album":"Platform four","art_path":"","position":92,"length":218})),
        ("mesh.audio", json!({"available":true,"percent":64,"muted":false})),
    ] {
        update(surface, service, payload);
    }
}

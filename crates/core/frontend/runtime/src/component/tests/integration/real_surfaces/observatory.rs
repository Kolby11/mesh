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
    fn forecast(node: &WidgetNode) -> Option<&WidgetNode> {
        if node.children.iter().any(|child| {
            child
                .attributes
                .get(Prop::Content)
                .is_some_and(|text| text == "Daily forecast")
        }) {
            return Some(node);
        }
        node.children.iter().find_map(forecast)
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
    let source = mesh_core_theme::ThemeSourceHandle::new(
        root().join("modules/themes/observatory"),
        "theme.css",
    )
    .unwrap();
    let theme =
        mesh_core_theme::load_theme_from_source(&source, "observatory", "Observatory").unwrap();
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

    click_on_narrow_surface(&mut surface, &theme, "toggleTransferHistory");
    assert!(
        rendered_text(&surface)
            .iter()
            .any(|label| label == "Resume")
    );
    assert!(
        rendered_text(&surface)
            .iter()
            .any(|label| label == "Sample 2 of 2")
    );
    assert!(
        rendered_text(&surface)
            .iter()
            .any(|label| label == "End of capture")
    );
    click_on_narrow_surface(&mut surface, &theme, "previousTransferSample");
    let inspected = rendered_text(&surface);
    for expected in [
        "Sample 1 of 2",
        "7.25 s before end",
        "Sample · 4.0 KiB/s",
        "Sample · 900 B/s",
    ] {
        assert!(
            inspected.iter().any(|label| label == expected),
            "{inspected:?}"
        );
    }
    click_on_narrow_surface(&mut surface, &theme, "nextTransferSample");
    assert!(
        rendered_text(&surface)
            .iter()
            .any(|label| label == "Sample · 420 B/s")
    );
    click_on_narrow_surface(&mut surface, &theme, "toggleTransferUnit");
    let rates = rendered_text(&surface);
    assert!(rates.iter().any(|label| label == "16.4 kbit/s"));
    assert!(rates.iter().any(|label| label == "3.4 kbit/s"));
    assert!(rates.iter().any(|label| label == "Peak · 32.8 kbit/s"));
    click_on_narrow_surface(&mut surface, &theme, "toggleTransferUnit");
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
    assert!(held.iter().any(|label| label == "8.0 KiB/s"));
    assert!(held.iter().any(|label| label == "Peak · 4.0 KiB/s"));
    click_on_narrow_surface(&mut surface, &theme, "toggleTransferHistory");
    assert!(
        rendered_text(&surface)
            .iter()
            .any(|label| label == "Peak · 8.0 KiB/s")
    );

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
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "switchyard",
            "switchyard-workspace",
            &[
                "Active route",
                "Channel occupancy",
                "IPv4 subnet calculator",
                "192.0.2.10/28",
            ],
        ),
        (
            "workbench",
            "workbench-workspace",
            &[
                "Processor board",
                "Swap use",
                "Tools",
                "25% of 16 GiB in use",
                "1.5 / 4.0 GiB",
                "Mean clock · 2.75 GHz",
                "Maximum · 4.50 GHz",
                "Integrated adapter",
                "Discrete adapter",
            ],
        ),
        (
            "kiln",
            "kiln-workspace",
            &[
                "12h 20m",
                "Sunrise ",
                "Sunset ",
                "Times in your time zone",
                "Wind scale",
                "Peak UV",
                "Bft 3",
                "Hourly forecast",
                "0°C",
                "1 / 2",
            ],
        ),
        (
            "phosphor",
            "phosphor-workspace",
            &["Epoch decoder", "Owner permissions", "U+03BB"],
        ),
        (
            "sorbet",
            "sorbet-workspace",
            &["Breathing pacer", "Water log", "Desk reset"],
        ),
        ("meridian", "meridian-ribbon", &["Settings"]),
        (
            "ledger",
            "ledger-workspace",
            &["Desk journal", "Margin note", "Focus session", "2h 35m"],
        ),
        (
            "pocket",
            "pocket-workspace",
            &["Lights out", "Tally", "Personal best"],
        ),
        (
            "draftboard",
            "draftboard-workspace",
            &["Scale ruler", "Trim allowance", "Pitch gauge"],
        ),
        (
            "spool",
            "spool-workspace",
            &["Jog transport", "Tap tempo", "Cue memory", "Night train"],
        ),
        (
            "meridian",
            "meridian-console",
            &["Workspaces", "Playback", "Energy"],
        ),
    ];
    let modules: Vec<_> = cases.iter().map(|(_, module, _)| *module).collect();
    let catalog = GlassCatalog::with_extra_modules(&modules);
    let art_dir = tempfile::tempdir().unwrap();
    let cover = art_dir.path().join("cover.svg");
    std::fs::write(&cover, r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="magenta"/></svg>"#).unwrap();
    let cover_pixels = |pixels: &PixelBuffer| {
        pixels
            .data()
            .chunks_exact(4)
            .filter(|p| *p == [255, 0, 255, 255])
            .count()
    };
    for &(id, module, expected) in cases {
        let mut surface = catalog.mount(module);
        use serde_json::json;
        match id {
            "meridian" | "pocket" => {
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
                    crate::component::testing::glass::glass_apps_payload(if id == "meridian" { 32 } else { 2 }, 32),
                );
                update(
                    &mut surface,
                    "mesh.power",
                    json!({"available":true,"level":72,"health_percent":94}),
                );
            }
            "kiln" => update(
                &mut surface,
                "mesh.weather",
                json!({
                    "available":true,"location":"Bratislava","condition":"Clear","feels_like":19,"unit":"C",
                    "humidity":42,"wind_speed":12,"uv_max":4.3,"sunrise":1700028000,"sunset":1700072400,
                    "updated_at":1700071200,
                    "hourly":[{"time":1700074800,"temperature":0,"condition":"clear"},
                              {"time":1700085600,"temperature":-4,"condition":"clear"}]
                }),
            ),
            "spool" => {
                update(
                    &mut surface,
                    "mesh.media",
                    json!({"available":true,"state":"playing","title":"Night train","artist":"Studio session","album":"Platform four","art_path":cover,"position":92,"length":218}),
                );
                update(
                    &mut surface,
                    "mesh.visualizer",
                    json!({"available":true,"active":true,"bars":[0.2,0.5,0.7,0.9,0.8,0.7,0.6,0.8,0.6,0.3,0.5,0.2,0.4,0.3,0.1,0.2]}),
                );
            }
            "workbench" | "ledger" => {
                update(
                    &mut surface,
                    "mesh.system",
                    json!({"available":true,"uptime":9330,"cpu_frequency_mhz":2750,"swap_total":4294967296_u64,"swap_used":1610612736_u64,"disk_used":32000000000_u64,"disk_total":128000000000_u64}),
                );
                update(
                    &mut surface,
                    "mesh.device",
                    json!({"available":true,"hostname":"workstation","os_name":"Linux","os_version":"6.12"}),
                );
                update(
                    &mut surface,
                    "mesh.hardware",
                    json!({"available":true,"gpus":["Integrated adapter","Discrete adapter"],"cpu_model":"Desktop processor","cpu_max_mhz":4500,"cpu_cores":8,"cpu_threads":16,"memory_total_bytes":17179869184_u64,"memory_available_bytes":12884901888_u64,"swap_total_bytes":2147483648_u64,"swap_free_bytes":1073741824_u64}),
                );
            }
            "switchyard" => update(
                &mut surface,
                "mesh.network-details",
                json!({"available":true,"connection":{"ip4":"192.0.2.10/28","interface":"wlan0"},"networks":[{"ssid":"Studio","channel":36,"band":"5 GHz"}],"saved":[{"name":"Studio","kind":"Wi-Fi"}]}),
            ),
            _ => {}
        }
        let source = mesh_core_theme::ThemeSourceHandle::new(
            root().join("modules/themes").join(id),
            "theme.css",
        )
        .unwrap();
        let theme = mesh_core_theme::load_theme_from_source(&source, id, id).unwrap();
        let resources = mesh_core_render::ResourcePaintConsumer::default();
        let _resource_scope = resources.enter();
        for width in [1280, 640, 390] {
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
            assert!(
                pixels.data().chunks_exact(4).any(|p| p[3] != 0),
                "{module} rendered an empty surface"
            );
            if id == "spool" {
                let tree = surface.last_tree.as_ref().unwrap();
                let image =
                    crate::component::testing::first_node_with_class_token(tree, "album-cover")
                        .unwrap();
                assert_eq!(
                    image
                        .attributes
                        .get(mesh_core_elements::Prop::Src)
                        .map(String::as_str),
                    cover.to_str()
                );
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                while cover_pixels(&pixels) < 32 * 32 {
                    mesh_core_render::poll_icon_raster_jobs();
                    if resources.take_ready() {
                        surface.request_paint();
                        surface
                            .paint_raster(
                                &theme,
                                SurfaceExtent::unpadded(width, 720),
                                &mut pixels,
                                1.0,
                            )
                            .unwrap();
                    }
                    assert!(
                        std::time::Instant::now() < deadline,
                        "missing cover at {width}px"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
            let tree = surface.last_tree.as_ref().unwrap();
            let node = |token| {
                crate::component::testing::first_node_with_class_token(tree, token)
                    .unwrap_or_else(|| panic!("{module}: missing {token}"))
            };
            if module == "meridian-console" {
                assert!(node("deck-scroll").resolved_scroll_metrics().max_y > 0.0);
                let energy = node("energy").layout;
                assert!(energy.y + energy.height <= 720.0);
            } else {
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
                    if width == 390 && matches!(id, "draftboard" | "workbench" | "phosphor") {
                        assert!(panel.resolved_scroll_metrics().max_y > 0.0, "{module}");
                    }
                }
            }
            let labels = rendered_text(&surface);
            for heading in expected {
                assert!(
                    labels.iter().any(|label| label.contains(heading)),
                    "{id}: missing {heading} in {labels:?}"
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
        if id == "pocket" {
            for tile in [0, 4, 7] {
                click_on_narrow_surface(&mut surface, &theme, "puzzleHint");
                let hint = format!("Press tile {}", tile + 1);
                assert!(rendered_text(&surface).contains(&hint));
                if tile == 4 {
                    remount(&mut surface, "@mesh/pocket-workspace");
                    let mut pixels = PixelBuffer::new(390, 720);
                    surface
                        .paint_raster(&theme, SurfaceExtent::unpadded(390, 720), &mut pixels, 1.0)
                        .unwrap();
                    assert!(rendered_text(&surface).contains(&hint));
                }
                click_on_narrow_surface(&mut surface, &theme, &format!("puzzleTile{tile}"));
            }
            assert!(
                rendered_text(&surface)
                    .iter()
                    .any(|label| label == "Solved · play again")
            );
        }
        if id == "spool" {
            assert!(rendered_text(&surface).contains(&"Pause".to_owned()));
            let tree = surface.last_tree.take().unwrap();
            for (reference, method) in [
                ("previousTrack", "previous"),
                ("togglePlayback", "play_pause"),
                ("nextTrack", "next"),
            ] {
                let key = first_node_with_ref(&tree, reference)
                    .unwrap()
                    .mesh_key()
                    .unwrap();
                let requests = surface.call_node_handler(&tree, key, "click", &[]).unwrap();
                assert!(
                    requests.iter().any(|request| matches!(request,
                        CoreRequest::ServiceCall { interface, command, .. }
                        if interface == "mesh.media" && command == method
                    )),
                    "{reference}: {requests:?}"
                );
            }
            surface.last_tree = Some(tree);
            click_on_narrow_surface(&mut surface, &theme, "toggleTrackTime");
            assert!(rendered_text(&surface).contains(&"−2:06".to_owned()));
            click_on_narrow_surface(&mut surface, &theme, "toggleTrackTime");
            assert!(rendered_text(&surface).contains(&"1:32".to_owned()));
            update(
                &mut surface,
                "mesh.media",
                json!({"available":true,"state":"paused","title":"Long session","art_path":"","position":3723.8,"length":7500}),
            );
            let mut pixels = PixelBuffer::new(390, 720);
            surface
                .paint_raster(&theme, SurfaceExtent::unpadded(390, 720), &mut pixels, 1.0)
                .unwrap();
            assert_eq!(cover_pixels(&pixels), 0, "previous track artwork remained");
            assert!(rendered_text(&surface).contains(&"1:02:03".to_owned()));
            click_on_narrow_surface(&mut surface, &theme, "markCue");
            click_on_narrow_surface(&mut surface, &theme, "toggleTrackTime");
            let labels = rendered_text(&surface);
            assert!(labels.contains(&"−1:02:57".to_owned()));
            assert!(labels.contains(&"1:02:03".to_owned()));
            click_on_narrow_surface(&mut surface, &theme, "clearCue");
            assert!(!rendered_text(&surface).contains(&"1:02:03".to_owned()));
            assert!(rendered_text(&surface).contains(&"−1:02:57".to_owned()));
            click_on_narrow_surface(&mut surface, &theme, "tapTempo");
            assert!(
                rendered_text(&surface)
                    .iter()
                    .any(|label| label == "Tap again")
            );
            click_on_narrow_surface(&mut surface, &theme, "resetTempo");
            assert!(
                rendered_text(&surface)
                    .iter()
                    .any(|label| label.contains("— BPM"))
            );
        }
        if id == "switchyard" {
            click_on_narrow_surface(&mut surface, &theme, "useActivePrefix");
            let labels = rendered_text(&surface);
            for expected in ["192.0.2.0/28", "255.255.255.240", "192.0.2.15"] {
                assert!(labels.iter().any(|label| label == expected), "{labels:?}");
            }
        }
        if id == "kiln" {
            click_on_narrow_surface(&mut surface, &theme, "nextForecast");
            let labels = rendered_text(&surface);
            assert!(labels.iter().any(|label| label == "-4°C"), "{labels:?}");
            assert!(labels.iter().any(|label| label == "2 / 2"), "{labels:?}");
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

#[test]
fn sorbet_water_log_keeps_today_while_browsing_history() {
    let catalog = GlassCatalog::with_extra_modules(&["sorbet-workspace"]);
    let mut surface = catalog.mount("sorbet-workspace");
    let theme = default_theme();
    let mut pixels = PixelBuffer::new(390, 720);
    let mut paint = |surface: &mut FrontendSurfaceComponent| {
        surface
            .paint_raster(&theme, SurfaceExtent::unpadded(390, 720), &mut pixels, 1.0)
            .unwrap();
    };
    paint(&mut surface);
    for (action, expected) in [
        ("waterAdd", "1 × 250 ml"),
        ("waterPrevious", "0 × 250 ml"),
        ("waterNext", "1 × 250 ml"),
    ] {
        click_on_narrow_surface(&mut surface, &theme, action);
        let labels = rendered_text(&surface);
        assert!(labels.iter().any(|label| label == expected), "{labels:?}");
    }
    remount(&mut surface, "@mesh/sorbet-workspace");
    paint(&mut surface);
    assert!(
        rendered_text(&surface)
            .iter()
            .any(|label| label == "1 × 250 ml")
    );
}

#[test]
fn sorbet_stopwatch_restores_running_and_paused_states() {
    let catalog = GlassCatalog::with_extra_modules(&["sorbet-workspace"]);
    let mut surface = catalog.mount("sorbet-workspace");
    let theme = default_theme();
    let mut pixels = PixelBuffer::new(390, 720);
    let mut paint = |surface: &mut FrontendSurfaceComponent| {
        surface
            .paint_raster(&theme, SurfaceExtent::unpadded(390, 720), &mut pixels, 1.0)
            .unwrap();
    };
    paint(&mut surface);
    for expected in ["Stop", "Start"] {
        click_on_narrow_surface(&mut surface, &theme, "stopwatchToggle");
        if expected == "Stop" {
            click_on_narrow_surface(&mut surface, &theme, "stopwatchLap");
        }
        remount(&mut surface, "@mesh/sorbet-workspace");
        paint(&mut surface);
        let tree = surface.last_tree.as_ref().unwrap();
        assert!(
            rendered_text(&surface)
                .iter()
                .any(|label| label.starts_with("Lap 1 · "))
        );
        let button = first_node_with_ref(tree, "stopwatchToggle").unwrap();
        let mut labels = Vec::new();
        collect_text_content(button, &mut labels);
        assert!(labels.iter().any(|label| label == expected), "{labels:?}");
    }
}

#[test]
fn sorbet_typescript_checklist_restores_and_restarts_across_mounts() {
    let catalog = GlassCatalog::with_extra_modules(&["sorbet-workspace"]);
    let mut surface = catalog.mount("sorbet-workspace");
    let theme = default_theme();
    let mut pixels = PixelBuffer::new(390, 720);
    let mut paint = |surface: &mut FrontendSurfaceComponent| {
        surface
            .paint_raster(&theme, SurfaceExtent::unpadded(390, 720), &mut pixels, 1.0)
            .unwrap();
    };
    paint(&mut surface);
    for item in ["desk", "tabs", "plan"] {
        click_on_narrow_surface(&mut surface, &theme, item);
    }
    remount(&mut surface, "@mesh/sorbet-workspace");
    paint(&mut surface);
    assert!(rendered_text(&surface).contains(&"Start fresh".to_owned()));
    click_on_narrow_surface(&mut surface, &theme, "newChecklist");
    remount(&mut surface, "@mesh/sorbet-workspace");
    paint(&mut surface);
    let labels = rendered_text(&surface);
    assert!(
        labels.iter().filter(|label| label.as_str() == "○").count() == 3,
        "{labels:?}"
    );
    assert!(!labels.contains(&"Start fresh".to_owned()));
}

#[test]
fn pocket_tally_recovers_a_reset_across_remounts() {
    let catalog = GlassCatalog::with_extra_modules(&["pocket-workspace"]);
    let mut surface = catalog.mount("pocket-workspace");
    let theme = default_theme();
    let mut pixels = PixelBuffer::new(390, 720);
    let mut paint = |surface: &mut FrontendSurfaceComponent| {
        surface
            .paint_raster(&theme, SurfaceExtent::unpadded(390, 720), &mut pixels, 1.0)
            .unwrap();
    };
    paint(&mut surface);
    for _ in 0..3 {
        click_on_narrow_surface(&mut surface, &theme, "tallyPlus");
    }
    for (action, expected) in [("tallyReset", "Undo reset"), ("tallyUndo", "3")] {
        click_on_narrow_surface(&mut surface, &theme, action);
        remount(&mut surface, "@mesh/pocket-workspace");
        paint(&mut surface);
        let labels = rendered_text(&surface);
        assert!(labels.iter().any(|label| label == expected), "{labels:?}");
    }
}

#[test]
fn ledger_focus_timer_restores_its_deadline_and_cancellation_across_mounts() {
    let catalog = GlassCatalog::with_extra_modules(&["ledger-workspace"]);
    let mut surface = catalog.mount("ledger-workspace");
    let theme = default_theme();
    let mut pixels = PixelBuffer::new(390, 720);
    let mut paint = |surface: &mut FrontendSurfaceComponent| {
        surface
            .paint_raster(&theme, SurfaceExtent::unpadded(390, 720), &mut pixels, 1.0)
            .unwrap();
    };
    paint(&mut surface);
    assert!(
        rendered_text(&surface)
            .iter()
            .any(|label| label == "Start 25 min")
    );
    click_on_narrow_surface(&mut surface, &theme, "focusPreset50");
    assert!(rendered_text(&surface).iter().any(|label| label == "50:00"));
    for expected in ["Cancel", "Start 50 min"] {
        click_on_narrow_surface(&mut surface, &theme, "focusToggle");
        remount(&mut surface, "@mesh/ledger-workspace");
        paint(&mut surface);
        let labels = rendered_text(&surface);
        assert!(labels.iter().any(|label| label == expected), "{labels:?}");
    }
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
            "profiles":["paper","pocket","spool","switchyard","ledger","workbench","liquid-glass","phosphor"]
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
        "height: 240px;"
    );
    for query in ["GLASS", "liquid-g", "liquid glass"] {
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

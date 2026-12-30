//! Frame cost of the Settings Appearance page under unrelated service traffic.
//!
//! Appearance is the largest shipped page (bounded 24+24 resource rows plus the
//! theme grid), and the shipped graph polls audio and network at ~1 Hz while it
//! is open. Those polls must not re-instantiate the page.

use super::*;
use mesh_core_frontend_shell_adapter::ShellComponent;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

#[test]
fn settings_pop_out_fills_the_configured_window_after_a_docked_frame() {
    let theme = default_theme();
    let mut settings =
        real_frontend_module_component("@mesh/settings", super::super::debug::settings_catalog());
    let mut buffer = PixelBuffer::new(1200, 900);
    settings
        .paint_raster(&theme, SurfaceExtent::unpadded(944, 724), &mut buffer, 1.0)
        .unwrap();
    settings.invalidate_interaction_restyle();
    assert!(settings.surface_role_changed(mesh_core_wayland::SurfaceRole::Window));
    for (width, height) in [(1200, 900), (760, 820)] {
        settings.invalidate_interaction_restyle();
        settings.surface_size_changed(width, height);
        settings
            .paint_raster(
                &theme,
                SurfaceExtent::unpadded(width, height).bound_by_compositor(true),
                &mut buffer,
                1.0,
            )
            .unwrap();
        let tree = settings.last_tree.as_ref().unwrap();
        let panel = first_node_by_class(tree, "settings-shell").unwrap();
        assert!(panel.state.window().windowed);
        assert_eq!(
            (panel.layout.width, panel.layout.height),
            (width as f32, height as f32),
            "style: {:?}/{:?}, margin: {:?}, attrs: {:?}, root: {:?}",
            panel.computed_style.width,
            panel.computed_style.height,
            panel.computed_style.margin,
            panel.attributes,
            tree.layout
        );
        assert_eq!((panel.layout.x, panel.layout.y), (0.0, 0.0));
    }
}

fn seed_large_resource_catalog(settings: &mut FrontendSurfaceComponent, count: usize) {
    let icon_themes = (0..count)
        .map(|index| {
            serde_json::json!({
                "id": format!("icon-theme-{index:03}"),
                "name": format!("Icon Theme {index:03}"),
                "inherits": ["hicolor"]
            })
        })
        .collect::<Vec<_>>();
    let font_families = (0..count)
        .map(|index| {
            serde_json::json!({
                "name": format!("Font Family {index:03}"),
                "face_count": 4,
                "monospace": index % 5 == 0
            })
        })
        .collect::<Vec<_>>();
    settings
        .handle_service_event(&ServiceEvent::Updated {
            service: "mesh.theme".into(),
            source_module: "@mesh/core-settings".into(),
            payload: serde_json::json!({
                "current": "mesh-default-dark",
                "theme_id": "mesh-default-dark",
                "is_dark": true,
                "themes": [{ "id": "mesh-default-dark", "label": "MESH Dark" }],
                "available": ["mesh-default-dark"],
                "system_resources": {
                    "active_icon_theme": "icon-theme-000",
                    "active_font_family": "Font Family 000",
                    "icon_themes": icon_themes,
                    "font_families": font_families
                }
            }),
        })
        .unwrap();
    settings.invalidate_script_state();
}

#[test]
#[ignore = "release-only appearance projection profile"]
fn appearance_theme_projection_profile() {
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(920, 900);
    let mut settings = appearance_surface(&theme, &mut buffer);
    let icons: Vec<_> = (0..240)
        .map(|i| serde_json::json!({"id": format!("icon-{i}")}))
        .collect();
    let fonts: Vec<_> = (0..240)
        .map(|i| serde_json::json!({"name": format!("font-{i}")}))
        .collect();
    let themes: Vec<_> = (0..100)
        .map(|i| {
            serde_json::json!({
                "id": format!("theme-{i}"), "label": format!("Theme {i}"),
                "recommends": {"fonts": ["missing", "font-239"], "icons": ["missing", "icon-239"]}
            })
        })
        .collect();
    let started = Instant::now();
    for i in 0..20 {
        settings
            .handle_service_event(&ServiceEvent::Updated {
                service: "mesh.theme".into(),
                source_module: "@mesh/core-settings".into(),
                payload: serde_json::json!({"current": format!("theme-{}", i % 2), "themes": themes,
                "system_resources": {"icon_themes": icons, "font_families": fonts}}),
            })
            .unwrap();
        settings.flush_reactive_effects();
    }
    eprintln!(
        "appearance projection: {:.3}ms/update (20 updates, 100 themes, 240 icons and fonts)",
        started.elapsed().as_secs_f64() * 50.0
    );
    settings
        .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
        .unwrap();
    fn contains_recommendation(node: &WidgetNode) -> bool {
        node.attributes
            .get(Prop::Content)
            .is_some_and(|text| text.contains("font-239") && text.contains("icon-239"))
            || node.children.iter().any(contains_recommendation)
    }
    assert!(contains_recommendation(
        settings.last_tree.as_ref().unwrap()
    ));
}

fn audio_payload(volume: u32) -> serde_json::Value {
    serde_json::json!({
        "volume": volume,
        "muted": false,
        "sink": "alsa_output.pci-0000_00_1f.3.analog-stereo",
        "sink_description": "Built-in Audio Analog Stereo",
    })
}

fn appearance_surface(theme: &Theme, buffer: &mut PixelBuffer) -> FrontendSurfaceComponent {
    let mut settings =
        real_frontend_module_component("@mesh/settings", super::super::debug::settings_catalog());
    settings
        .paint_raster(theme, SurfaceExtent::unpadded(920, 900), buffer, 1.0)
        .unwrap();
    seed_large_resource_catalog(&mut settings, 240);
    settings
        .call_namespaced_handler("__mesh_embed__::@mesh/settings::showPage", &[serde_json::json!("appearance")])
        .unwrap();
    settings
        .paint_raster(theme, SurfaceExtent::unpadded(920, 900), buffer, 1.0)
        .unwrap();
    settings
}

fn open_appearance_resource_lists(settings: &mut FrontendSurfaceComponent) {
    for handler in ["onToggleIcons", "onToggleFonts"] {
        settings
            .call_namespaced_handler(
                &format!("__mesh_embed__::@mesh/settings/local:AppearancePage::{handler}"),
                &[],
            )
            .unwrap();
    }
}

fn publish_audio_percent(settings: &mut FrontendSurfaceComponent, percent: u32) {
    let payload = serde_json::json!({
        "available": true,
        "percent": percent,
        "muted": false,
    });
    settings
        .handle_service_event(&ServiceEvent::Updated {
            service: "mesh.audio".into(),
            source_module: "@mesh/pipewire-audio".into(),
            payload,
        })
        .unwrap();
}

fn publish_audio(settings: &mut FrontendSurfaceComponent, volume: u32) {
    settings
        .handle_service_event(&ServiceEvent::Updated {
            service: "mesh.audio".into(),
            source_module: "@mesh/pipewire-audio".into(),
            payload: audio_payload(volume),
        })
        .unwrap();
}

#[test]
fn unread_audio_updates_schedule_no_frame() {
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(920, 900);
    let mut settings = appearance_surface(&theme, &mut buffer);

    // Settle: the first audio payload is genuinely new to every runtime.
    publish_audio(&mut settings, 10);
    settle(&mut settings, &theme, &mut buffer);

    // No template expression reads the changed fields and the Audio page's
    // effect writes nothing for them, so the update must not schedule a frame
    // that would rebuild or restyle the page.
    publish_audio(&mut settings, 11);
    assert!(
        !settings.wants_render(),
        "an audio update no template or effect consumes must not schedule a frame"
    );

    let text = settings
        .display_list_paint_commands()
        .iter()
        .filter_map(|command| match &command.node.content {
            mesh_core_render::display_list::DisplayPaintContent::Text(text) => {
                Some(text.text.to_string())
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(
        text.iter().any(|text| text == "Accent colour"),
        "Appearance content must survive an unread audio update: {text:?}"
    );
    assert!(
        text.iter().any(|text| text.starts_with("Icon Theme")),
        "the bounded icon-theme rows must survive an unread audio update"
    );
}

/// A page that is not showing is not built, so a volume change does no work
/// for the visible Appearance page, and the Audio page opens on the current
/// value. Once visible, the Audio page derives its labels in an effect: a
/// volume change writes those bound globals, which must patch the bindings in
/// place instead of rebuilding the page, and match a full rebuild.
#[test]
fn audio_volume_is_not_built_while_hidden_and_patches_without_rebuild_when_shown() {
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(920, 900);
    let mut settings = appearance_surface(&theme, &mut buffer);
    publish_audio_percent(&mut settings, 10);
    settle(&mut settings, &theme, &mut buffer);
    let _ = settings.take_invalidation_snapshot();

    publish_audio_percent(&mut settings, 40);
    if settings.wants_render() {
        settings
            .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
            .unwrap();
        let snapshot = settings.take_invalidation_snapshot();
        assert!(
            snapshot.is_none_or(|snapshot| !snapshot.full_rebuild),
            "a service update for a page that is not showing must not rebuild the visible page"
        );
    }
    let mut texts = Vec::new();
    all_texts(settings.last_tree.as_ref().unwrap(), &mut texts);
    assert!(!texts.iter().any(|text| text == "40%"), "{texts:?}");

    settings
        .call_namespaced_handler("__mesh_embed__::@mesh/settings::showPage", &[serde_json::json!("audio")])
        .unwrap();
    settle(&mut settings, &theme, &mut buffer);
    let mut opened = Vec::new();
    all_texts(settings.last_tree.as_ref().unwrap(), &mut opened);
    assert!(opened.iter().any(|text| text == "40%"), "{opened:?}");
    let _ = settings.take_invalidation_snapshot();

    publish_audio_percent(&mut settings, 55);
    assert!(
        settings.wants_render(),
        "a bound volume write must schedule a frame"
    );
    settings
        .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
        .unwrap();
    let snapshot = settings
        .take_invalidation_snapshot()
        .expect("the volume frame records invalidation");
    assert!(snapshot.patched_node_count > 0, "{snapshot:?}");
    assert!(!snapshot.full_rebuild);
    assert_eq!(snapshot.component.script_narrow, 0);

    let patched = {
        let mut texts = Vec::new();
        all_texts(settings.last_tree.as_ref().unwrap(), &mut texts);
        texts
    };
    assert!(patched.iter().any(|text| text == "55%"), "{patched:?}");

    settle(&mut settings, &theme, &mut buffer);
    settings.invalidate_script_state();
    settle(&mut settings, &theme, &mut buffer);
    let mut rebuilt = Vec::new();
    all_texts(settings.last_tree.as_ref().unwrap(), &mut rebuilt);
    assert_eq!(patched, rebuilt, "patched text must match a full rebuild");
}

fn dump_stages(label: &str, records: Vec<ComponentProfilingRecord>, frames: u32) {
    let mut totals: BTreeMap<&'static str, (Duration, u32)> = BTreeMap::new();
    let mut attribution: BTreeMap<String, (Duration, u32)> = BTreeMap::new();
    for record in records {
        let trigger = record.trigger_kind.as_deref().unwrap_or("");
        // Attribution/waste records break a primary record down; counting them
        // alongside it double-counts the frame.
        if let Some(key) = trigger.strip_prefix("attribution:") {
            let entry = attribution
                .entry(format!("{}/{key}", record.stage.label()))
                .or_default();
            entry.0 += record.duration;
            entry.1 += 1;
            continue;
        }
        if trigger.starts_with("waste:") {
            continue;
        }
        let entry = totals.entry(record.stage.label()).or_default();
        entry.0 += record.duration;
        entry.1 += 1;
    }
    eprintln!("--- {label} ({frames} frames) ---");
    let mut rows = totals.into_iter().collect::<Vec<_>>();
    rows.sort_by_key(|(_, (duration, _))| std::cmp::Reverse(*duration));
    for (stage, (duration, count)) in rows {
        eprintln!(
            "  {stage:<32} total {:>9.3}ms  n={count:<5} per-frame {:>7.3}ms",
            duration.as_secs_f64() * 1000.0,
            duration.as_secs_f64() * 1000.0 / frames as f64
        );
    }
    let mut rows = attribution.into_iter().collect::<Vec<_>>();
    rows.sort_by_key(|(_, (duration, _))| std::cmp::Reverse(*duration));
    rows.truncate(12);
    for (key, (duration, count)) in rows {
        eprintln!(
            "    * {key:<50} {:>7.3}ms/frame n={count}",
            duration.as_secs_f64() * 1000.0 / frames as f64
        );
    }
}

// cargo test -p mesh-core-frontend-runtime --release -- appearance_frame_cost_profile --ignored --nocapture
#[test]
#[ignore = "release-only Appearance frame-cost profile"]
fn appearance_frame_cost_profile() {
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(920, 900);
    let mut settings = appearance_surface(&theme, &mut buffer);

    fn count_nodes(node: &WidgetNode) -> usize {
        1 + node.children.iter().map(count_nodes).sum::<usize>()
    }
    eprintln!(
        "appearance tree nodes: {}",
        count_nodes(settings.last_tree.as_ref().unwrap())
    );

    for volume in 0..10u32 {
        publish_audio(&mut settings, volume);
        settings
            .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
            .unwrap();
    }
    // Let the page-enter transitions finish so the loops below measure only
    // what each update schedules.
    while settings.wants_render() {
        settings
            .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
            .unwrap();
    }

    const FRAMES: u32 = 60;

    // Profiling attribution costs real time, so take the wall-clock numbers
    // first and use the instrumented pass only for the breakdown.
    // Like `Shell::render_components`, paint only when the update scheduled a
    // frame: an update nothing reads must not schedule one.
    let mut service_frames = 0u32;
    let started = Instant::now();
    for volume in 0..FRAMES {
        publish_audio(&mut settings, volume % 100);
        if settings.wants_render() {
            service_frames += 1;
            settings
                .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
                .unwrap();
        }
    }
    let service = started.elapsed();
    eprintln!("unrelated service updates that scheduled a frame: {service_frames}/{FRAMES}");

    // The hidden Audio page's effect turns a volume change into writes of
    // its bound globals; those must patch the bindings, not rebuild the tree.
    let mut read_frames = 0u32;
    let started = Instant::now();
    for tick in 0..FRAMES {
        publish_audio_percent(&mut settings, tick % 100);
        if settings.wants_render() {
            read_frames += 1;
            settings
                .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
                .unwrap();
        }
    }
    let read_service = started.elapsed();
    eprintln!("hidden-page volume updates that scheduled a frame: {read_frames}/{FRAMES}");

    let started = Instant::now();
    for _ in 0..FRAMES {
        settings.invalidate_paint();
        settings
            .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
            .unwrap();
    }
    let paint_only = started.elapsed();

    let scroll_id =
        first_node_with_class_token(settings.last_tree.as_ref().unwrap(), "resource-list")
            .expect("resource list")
            .id;
    let started = Instant::now();
    for tick in 0..FRAMES {
        settings.scroll_offsets.insert(
            scroll_id,
            mesh_core_interaction::ScrollOffsetState {
                x: 0.0,
                y: (tick % 30) as f32 * 4.0,
            },
        );
        settings.invalidate(ComponentDirtyFlags::PAINT | ComponentDirtyFlags::METRICS);
        settings
            .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
            .unwrap();
    }
    let scroll = started.elapsed();

    let started = Instant::now();
    for _ in 0..FRAMES {
        settings.flush_reactive_effects();
    }
    let hooks = started.elapsed();

    for (label, elapsed) in [
        ("unrelated service update", service),
        ("hidden-page volume update", read_service),
        ("paint only", paint_only),
        ("resource-list scroll", scroll),
        ("render hooks alone", hooks),
    ] {
        eprintln!(
            "{label:<26} {:>9.3}ms total, {:>7.3}ms per frame",
            elapsed.as_secs_f64() * 1000.0,
            elapsed.as_secs_f64() * 1000.0 / FRAMES as f64
        );
    }
    eprintln!(
        "MESH_PERF metric=appearance_service_frame_ms value={:.4}",
        service.as_secs_f64() * 1000.0 / FRAMES as f64
    );

    settings.set_profiling_enabled(true);
    settings.style_rule_attribution = true;
    let _ = settings.take_profiling_records();
    for volume in 0..FRAMES {
        publish_audio(&mut settings, volume % 100);
        if settings.wants_render() {
            settings
                .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
                .unwrap();
        }
    }
    dump_stages(
        "unrelated service update",
        settings.take_profiling_records(),
        FRAMES,
    );

    for tick in 0..FRAMES {
        publish_audio_percent(&mut settings, tick % 100);
        if settings.wants_render() {
            settings
                .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
                .unwrap();
        }
    }
    dump_stages(
        "hidden-page volume update",
        settings.take_profiling_records(),
        FRAMES,
    );
}

fn static_appearance(theme: &Theme) -> (FrontendSurfaceComponent, PixelBuffer) {
    let mut surface =
        real_frontend_module_component("@mesh/settings", super::super::debug::settings_catalog());
    reduce_motion(&mut surface);
    let mut pixels = PixelBuffer::new(920, 900);
    let extent = SurfaceExtent::unpadded(920, 900);
    surface
        .paint_raster(theme, extent, &mut pixels, 1.0)
        .unwrap();
    seed_large_resource_catalog(&mut surface, 240);
    surface
        .call_namespaced_handler(
            "__mesh_embed__::@mesh/settings::showPage",
            &[serde_json::json!("appearance")],
        )
        .unwrap();
    paint_until_resources_settle(|| {
        surface.request_paint();
        surface
            .paint_raster(theme, extent, &mut pixels, 1.0)
            .unwrap();
    }
    (surface, pixels)
}

#[test]
fn theme_switch_first_frame_matches_fresh_settings_in_both_material_modes() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let dark = super::settings::settings_material_theme(&shipped_default_theme_mode("dark"));
    let light = super::settings::settings_material_theme(&shipped_default_theme_mode("light"));
    let (mut settings, mut pixels) = static_appearance(&dark);
    let dark_reference = pixels.data().to_vec();
    let (_, light_reference) = static_appearance(&light);
    assert!(dark_reference.as_slice() != light_reference.data());
    settings.set_profiling_enabled(true);
    for (theme, reference) in [
        (&light, light_reference.data()),
        (&dark, dark_reference.as_slice()),
    ] {
        settings.theme_changed().unwrap();
        settings
            .paint_raster(theme, SurfaceExtent::unpadded(920, 900), &mut pixels, 1.0)
            .unwrap();
        let changed = pixels
            .data()
            .iter()
            .zip(reference)
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(changed, 0, "palette differs from a fresh Settings page");
        assert!(
            !settings.take_profiling_records().iter().any(|record| {
                record.stage == mesh_core_debug::ProfilingStage::TreeBuild
                    && record.trigger_kind.as_deref() == Some("rebuild")
            }),
            "a palette-only change should keep the authored tree"
        );
    }
}

#[test]
#[ignore = "CPU profile of first paint across Material palettes"]
fn theme_switch_material_cpu_profile() {
    use super::super::component_memo::cpu_ns;

    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let modes = [
        super::settings::settings_material_theme(&shipped_default_theme_mode("light")),
        super::settings::settings_material_theme(&shipped_default_theme_mode("dark")),
    ];
    let switches = 6;
    for pair in 0..3 {
        let mut reference: Option<PixelBuffer> = None;
        for rebuild in [pair % 2 == 0, pair % 2 != 0] {
            let (mut settings, mut pixels) = static_appearance(&modes[1]);
            settings.set_profiling_enabled(true);
            let mut total = 0;
            let mut builds = 0;
            for step in 0..switches {
                if rebuild {
                    settings.invalidate_script_state();
                }
                let start = cpu_ns();
                settings.theme_changed().unwrap();
                settings
                    .paint_raster(
                        &modes[step % 2],
                        SurfaceExtent::unpadded(920, 900),
                        &mut pixels,
                        1.0,
                    )
                    .unwrap();
                total += cpu_ns() - start;
                builds += settings
                    .take_profiling_records()
                    .iter()
                    .filter(|record| {
                        record.stage == mesh_core_debug::ProfilingStage::TreeBuild
                            && record.trigger_kind.as_deref() == Some("rebuild")
                    })
                    .count();
            }
            assert_eq!(builds, if rebuild { switches } else { 0 });
            if let Some(full) = &reference {
                assert!(
                    pixels.data() == full.data(),
                    "material palette pixels differ"
                );
            } else {
                reference = Some(pixels);
            }
            println!(
                "MESH_PERF metric=theme_switch_material pair={pair} rebuild={rebuild} frames={switches} cpu_us={:.2} builds={builds}",
                total as f64 / switches as f64 / 1000.,
            );
        }
    }
}

// cargo test -p mesh-core-frontend-runtime --release -- theme_switch_frame_cost_profile --ignored --nocapture
#[test]
#[ignore = "release-only theme switch frame-cost profile"]
fn theme_switch_frame_cost_profile() {
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(920, 900);
    let mut settings = appearance_surface(&theme, &mut buffer);
    while settings.wants_render() {
        settings
            .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
            .unwrap();
    }

    const SWITCHES: u32 = 10;
    let mut changed = Duration::ZERO;
    let mut painted = Duration::ZERO;
    for _ in 0..SWITCHES {
        let started = Instant::now();
        settings.theme_changed().unwrap();
        changed += started.elapsed();
        let started = Instant::now();
        settings
            .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
            .unwrap();
        painted += started.elapsed();
        while settings.wants_render() {
            settings
                .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
                .unwrap();
        }
    }
    eprintln!(
        "theme switch: theme_changed {:.3}ms, first paint {:.3}ms (mean of {SWITCHES})",
        changed.as_secs_f64() * 1000.0 / SWITCHES as f64,
        painted.as_secs_f64() * 1000.0 / SWITCHES as f64
    );

    settings.set_profiling_enabled(true);
    let _ = settings.take_profiling_records();
    for _ in 0..SWITCHES {
        settings.theme_changed().unwrap();
        settings
            .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
            .unwrap();
    }
    dump_stages(
        "theme switch first paint",
        settings.take_profiling_records(),
        SWITCHES,
    );
}

/// One presented frame as `Shell::render_components_inner` drives it for a
/// settled surface: paint only when the component wants a frame, and take the
/// loop's single corrective pass when `wants_immediate_rerender` asks for it.
/// Returns how many passes ran.
fn render_loop_frame(
    settings: &mut FrontendSurfaceComponent,
    theme: &Theme,
    buffer: &mut PixelBuffer,
) -> u32 {
    if !settings.wants_render() {
        return 0;
    }
    let mut passes = 0;
    loop {
        settings
            .paint_raster(
                theme,
                SurfaceExtent::unpadded(920, 900).bound_by_compositor(
                    settings.surface_role() == mesh_core_wayland::SurfaceRole::Window,
                ),
                buffer,
                1.0,
            )
            .unwrap();
        passes += 1;
        if !settings.wants_immediate_rerender() || passes >= 2 {
            return passes;
        }
        settings.invalidate_surface_config();
    }
}

/// Settings in the glass profile: the liquid-glass pack under the glass
/// material Settings declares.
fn glass_settings_theme() -> Theme {
    let pack = shipped_theme_file("liquid-glass", "theme.css");
    super::settings::settings_material_theme(&pack)
}

fn percentile(sorted: &[Duration], fraction: f64) -> Duration {
    let index = ((sorted.len() - 1) as f64 * fraction).round() as usize;
    sorted[index]
}

/// Touchpad scroll of the Appearance page through real `TwoFingerScroll`
/// input and the render loop's rerender decision, then the momentum tail.
/// Unlike `paint_only_frame_speedup`, which invalidates `PAINT` directly, this
/// sees what the scroll input and the momentum ticks invalidate and whether
/// each frame is painted more than once.
///
// cargo test -p mesh-core-frontend-runtime --release -- settings_scroll_frame_gate --ignored --nocapture
// `MESH_SCROLL_GLASS=1` uses the glass material Settings has in the glass profile.
// `MESH_SCROLL_WINDOWED=1` compares the promoted, compositor-sized window.
#[test]
#[ignore = "release-only Settings touchpad-scroll frame gate"]
fn d9_settings_scroll_frame_gate() {
    const FINGER_FRAMES: u32 = 60;
    const MOMENTUM_FRAMES: u32 = 30;
    const FRAME_INTERVAL: Duration = Duration::from_millis(16);

    let theme = if std::env::var_os("MESH_SCROLL_GLASS").is_some() {
        glass_settings_theme()
    } else {
        default_theme()
    };
    let mut buffer = PixelBuffer::new(920, 900);
    let mut settings = appearance_surface(&theme, &mut buffer);
    open_appearance_resource_lists(&mut settings);
    if std::env::var_os("MESH_SCROLL_WINDOWED").is_some() {
        settings.surface_role_changed(mesh_core_wayland::SurfaceRole::Window);
    }
    for _ in 0..4 {
        render_loop_frame(&mut settings, &theme, &mut buffer);
    }

    // A point the page scroller owns, not one of the nested resource lists.
    let (page_id, x, y) = {
        let tree = settings.last_tree.as_ref().unwrap();
        let page = first_node_with_class_token(tree, "settings-scroll").expect("page scroller");
        let layout = &page.layout;
        let candidates = (1..20).flat_map(|row| {
            (1..8).map(move |column| {
                (
                    layout.x + layout.width * column as f32 / 8.0,
                    layout.y + layout.height * row as f32 / 20.0,
                )
            })
        });
        let (x, y) = candidates
            .into_iter()
            .find(|&(x, y)| {
                find_scrollable_at_with_limits(tree, x, y).is_some_and(|hit| hit.node_id == page.id)
            })
            .expect("a point owned by the page scroller");
        (page.id, x, y)
    };

    // In a session the pointer is already over the page when the fingers go
    // down. Hover it first and let hover transitions finish, so the frames
    // below measure scrolling, not the first hover.
    settings
        .handle_input(&theme, 920, 900, ComponentInput::PointerMove { x, y })
        .unwrap();
    let settle_started = Instant::now();
    while render_loop_frame(&mut settings, &theme, &mut buffer) > 0 {
        assert!(
            settle_started.elapsed() < Duration::from_secs(2),
            "the page still wants frames 2s after the pointer arrived"
        );
        std::thread::sleep(FRAME_INTERVAL);
    }

    // `MESH_SCROLL_STAGES=1` prints per-stage attribution; stage profiling
    // perturbs frame timing, so the gate numbers are only valid without it.
    let dump_stages = std::env::var_os("MESH_SCROLL_STAGES").is_some();
    if dump_stages {
        settings.set_profiling_enabled(true);
        let _ = settings.take_profiling_records();
    }
    let mut frame_times = Vec::new();
    let mut passes = 0u32;
    let mut frames = 0u32;
    let mut style_frames = 0u32;
    let mut rebuilt_entries = 0u64;
    let mut rebuilt_commands = 0u64;
    let mut run_frame = |settings: &mut FrontendSurfaceComponent,
                         frame_times: &mut Vec<Duration>| {
        let started = Instant::now();
        let frame_passes = render_loop_frame(settings, &theme, &mut buffer);
        if frame_passes > 0 {
            frame_times.push(started.elapsed());
            frames += 1;
            passes += frame_passes;
            let metrics = settings.retained_display_list.last_metrics();
            rebuilt_entries += metrics.entries_rebuilt;
            rebuilt_commands += metrics.subtree_commands_rebuilt;
            // The gesture's first frame claims scroll ownership, a one-time
            // interaction restyle. Every later frame must stay paint-only.
            if frames > 1
                && settings
                    .last_dirty_types
                    .contains(ComponentDirtyFlags::STYLE)
            {
                style_frames += 1;
            }
        }
    };

    for _ in 0..FINGER_FRAMES {
        let frame_started = Instant::now();
        settings
            .handle_input(
                &theme,
                920,
                900,
                ComponentInput::TwoFingerScroll {
                    x,
                    y,
                    dx: 0.0,
                    dy: -4.0,
                },
            )
            .unwrap();
        run_frame(&mut settings, &mut frame_times);
        std::thread::sleep(FRAME_INTERVAL.saturating_sub(frame_started.elapsed()));
    }
    let after_fingers = settings.scroll_offsets[&page_id].y;
    let shifted_finger_frames = settings.scroll_shifted_frames;
    for _ in 0..MOMENTUM_FRAMES {
        let frame_started = Instant::now();
        run_frame(&mut settings, &mut frame_times);
        std::thread::sleep(FRAME_INTERVAL.saturating_sub(frame_started.elapsed()));
    }
    let after_momentum = settings.scroll_offsets[&page_id].y;
    // Whole-pixel finger frames over the page's uniform backdrop move their
    // retained viewport pixels in place; fractional momentum frames replay.
    let shifted_fraction = f64::from(shifted_finger_frames as u32) / f64::from(FINGER_FRAMES);
    eprintln!(
        "scroll shifts: {shifted_finger_frames}/{FINGER_FRAMES} finger frames, {} momentum",
        settings.scroll_shifted_frames - shifted_finger_frames
    );
    println!("MESH_PERF metric=settings_scroll_shifted_fraction value={shifted_fraction:.6}");
    if dump_stages {
        super::navigation_profile::dump_stages(
            "settings scroll",
            settings.take_profiling_records(),
            FINGER_FRAMES + MOMENTUM_FRAMES,
        );
    }

    assert!(
        !frame_times.is_empty(),
        "scroll must produce measured frames"
    );
    frame_times.sort();
    println!(
        "MESH_PERF metric=d9_scroll_p90_ms value={:.6}",
        percentile(&frame_times, 0.9).as_secs_f64() * 1000.0
    );
    let p50 = percentile(&frame_times, 0.5);
    let p90 = percentile(&frame_times, 0.9);
    eprintln!(
        "settings scroll: {frames} frames, {passes} passes, {style_frames} restyled after the first; \
         offset {after_fingers:.1} after fingers, {after_momentum:.1} after momentum; \
         frame p50 {:.3}ms p90 {:.3}ms",
        p50.as_secs_f64() * 1000.0,
        p90.as_secs_f64() * 1000.0,
    );
    eprintln!(
        "MESH_PERF metric=settings_scroll_frame_ms value={:.4} p90={:.4} frames={frames} passes={passes} style_frames={style_frames}",
        p50.as_secs_f64() * 1000.0,
        p90.as_secs_f64() * 1000.0,
    );
    eprintln!(
        "scroll retention: {rebuilt_entries} entries rebuilt, {rebuilt_commands} commands rebuilt; {} retained commands, {} retained nodes",
        settings
            .retained_display_list
            .frame_paint_plan()
            .topology
            .commands
            .len(),
        settings
            .retained_display_list
            .frame_paint_plan()
            .nodes()
            .len()
    );

    assert!(after_fingers > 0.0, "finger input must scroll the page");
    assert!(
        after_momentum > after_fingers,
        "momentum must carry the page after the fingers lift"
    );
    assert_eq!(passes, frames, "a scroll frame must be painted once");
    assert_eq!(
        style_frames, 0,
        "no scroll frame after the gesture's first may restyle"
    );
}

/// Every scroll frame of the shipped Appearance page must match a fresh
/// full paint of the same display list. The workload includes both finger
/// gestures and the fractional offsets in the momentum tail.
#[test]
fn settings_scroll_repaints_match_full_paint() {
    let resources = mesh_core_render::ResourcePaintConsumer::default();
    let _resource_scope = resources.enter();
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(920, 900);
    let mut settings = appearance_surface(&theme, &mut buffer);
    open_appearance_resource_lists(&mut settings);
    for _ in 0..4 {
        render_loop_frame(&mut settings, &theme, &mut buffer);
    }
    let (page_id, x, y) = {
        let tree = settings.last_tree.as_ref().unwrap();
        let page = first_node_with_class_token(tree, "settings-scroll").expect("page scroller");
        assert!(
            page.resolved_scroll_metrics().max_y > 0.0,
            "expanded resource lists must overflow"
        );
        let (x, y) = (1..20)
            .map(|row| {
                (
                    page.layout.x + page.layout.width / 2.0,
                    page.layout.y + page.layout.height * row as f32 / 20.0,
                )
            })
            .find(|&(x, y)| {
                find_scrollable_at_with_limits(tree, x, y).is_some_and(|hit| hit.node_id == page.id)
            })
            .expect("a point owned by the page scroller");
        (page.id, x, y)
    };
    settings
        .handle_input(&theme, 920, 900, ComponentInput::PointerMove { x, y })
        .unwrap();
    while render_loop_frame(&mut settings, &theme, &mut buffer) > 0 {}

    let assert_matches_full_paint =
        |settings: &mut FrontendSurfaceComponent, buffer: &mut PixelBuffer, label: &str| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                mesh_core_render::poll_icon_resolution_jobs();
                mesh_core_render::poll_icon_raster_jobs();
                mesh_core_render::poll_glyph_raster_jobs();
                mesh_core_render::poll_image_decode_jobs();
                if resources.take_ready() {
                    settings.request_paint();
                    render_loop_frame(settings, &theme, buffer);
                }
                let selected = settings.retained_display_list.select_paint_commands(
                    Some(DamageRect {
                        x: 0,
                        y: 0,
                        width: 920,
                        height: 900,
                    }),
                    mesh_core_render::DisplayListRepaintPolicy::FullSurface,
                );
                let mut fresh = PixelBuffer::new(920, 900);
                mesh_core_render::paint_selected_display_list_for_module_with_profiling_metrics(
                    &selected,
                    &mut fresh,
                    1.0,
                    None,
                    None,
                    None,
                    Some("@mesh/settings"),
                );
                // A completion drained during the reference paint must reach the
                // retained surface through the same repaint path as the runtime.
                if resources.is_ready()
                    || mesh_core_render::icon_resolution_jobs_pending()
                    || mesh_core_render::icon_raster_jobs_pending()
                    || mesh_core_render::glyph_raster_jobs_pending()
                    || mesh_core_render::image_decode_jobs_pending()
                {
                    assert!(Instant::now() < deadline, "resources never settled");
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                }
                let mut differing = 0usize;
                let mut worst = 0u8;
                for (painted, full) in buffer.data().chunks(4).zip(fresh.data().chunks(4)) {
                    let delta = painted
                        .iter()
                        .zip(full)
                        .map(|(a, b)| a.abs_diff(*b))
                        .max()
                        .unwrap_or(0);
                    if delta > 0 {
                        differing += 1;
                        worst = worst.max(delta);
                    }
                }
                assert!(
                    differing == 0,
                    "{label}: {differing} pixels differ, worst channel delta {worst}"
                );
                break;
            }
        };
    let dy_steps = [-4.0, -4.0, -8.0, -4.0, 4.0, -3.5, -4.0, -12.0, 8.0, -4.0];
    for (frame, dy) in dy_steps.into_iter().enumerate() {
        settings
            .handle_input(
                &theme,
                920,
                900,
                ComponentInput::TwoFingerScroll { x, y, dx: 0.0, dy },
            )
            .unwrap();
        render_loop_frame(&mut settings, &theme, &mut buffer);
        assert_matches_full_paint(
            &mut settings,
            &mut buffer,
            &format!("frame {frame} (dy {dy})"),
        );
    }
    // Momentum offsets land on device pixels, so its frames shift too.
    for frame in 0..20 {
        std::thread::sleep(Duration::from_millis(8));
        if render_loop_frame(&mut settings, &theme, &mut buffer) == 0 {
            break;
        }
        assert_matches_full_paint(
            &mut settings,
            &mut buffer,
            &format!("momentum frame {frame}"),
        );
    }
    assert!(settings.scroll_shifted_frames > 0, "parity must exercise shifted pixels");
    assert!(
        settings.scroll_offsets[&page_id].y > 0.0,
        "the parity workload must scroll"
    );
}

fn settle(settings: &mut FrontendSurfaceComponent, theme: &Theme, buffer: &mut PixelBuffer) {
    let started = Instant::now();
    let mut frames = 0;
    while settings.wants_render() {
        let frame = Instant::now();
        settings
            .paint_raster(theme, SurfaceExtent::unpadded(920, 900), buffer, 1.0)
            .unwrap();
        frames += 1;
        if !settings.wants_render() {
            break;
        }
        assert!(
            frames < 600 && started.elapsed() < Duration::from_secs(2),
            "Appearance still active after {frames} frames in {:?}: dirty={:?}, transitions={}, keyframes={}, layout={}, immediate={}",
            started.elapsed(),
            settings.dirty_types,
            !settings.transitions.is_empty(),
            settings.has_active_keyframe_animation,
            !settings.layout_animator.is_idle(),
            settings.wants_immediate_rerender(),
        );
        // Timed animations advance on the clock. Only corrective passes run
        // immediately in the shell, so fast paints must still wait for a tick.
        if !settings.wants_immediate_rerender() {
            std::thread::sleep(Duration::from_millis(16).saturating_sub(frame.elapsed()));
        }
    }
}

/// Text content of every `<text>`, including hidden pages.
fn all_texts(node: &WidgetNode, output: &mut Vec<String>) {
    if node.tag == "text"
        && let Some(content) = node.attributes.get(Prop::Content)
    {
        output.push(content.clone());
    }
    for child in &node.children {
        all_texts(child, output);
    }
}

#[test]
fn service_observation_token_follows_the_summary() {
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(920, 900);
    let settings = appearance_surface(&theme, &mut buffer);
    let token = settings.service_observation_token();
    let summary = settings.service_observation_summary();
    assert!(token.is_some());
    assert!(
        summary
            .as_ref()
            .is_some_and(|summary| !summary.update_services.is_empty()),
        "the Appearance page reads services"
    );
    assert_eq!(settings.service_observation_token(), token);
    for runtime in settings.runtimes.lock().unwrap().values() {
        runtime.script_ctx.clear_tracked_service_fields();
        runtime.script_ctx.clear_subscribed_interface_events();
    }
    assert_ne!(settings.service_observation_summary(), summary);
    assert_ne!(settings.service_observation_token(), token);
}

// cargo test -p mesh-core-frontend-runtime --release -- service_observation_token_profile --ignored --nocapture
#[test]
#[ignore = "release-only per-frame service observation check"]
fn service_observation_token_profile() {
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(920, 900);
    let settings = appearance_surface(&theme, &mut buffer);
    let runtimes = settings.runtimes.lock().unwrap().len();
    for run in 0..3 {
        let started = Instant::now();
        for _ in 0..10_000 {
            std::hint::black_box(settings.service_observation_summary());
        }
        let summary = started.elapsed();
        let started = Instant::now();
        for _ in 0..10_000 {
            std::hint::black_box(settings.service_observation_token());
        }
        let token = started.elapsed();
        eprintln!(
            "service observation: runtimes={runtimes} frames=10000 run={run} summary={summary:?} token={token:?} ratio={:.1}",
            summary.as_secs_f64() / token.as_secs_f64()
        );
    }
}

/// CPU cost of a promoted Settings window following an interactive resize, one
/// new size per frame, on the CPU raster path.
#[test]
#[ignore = "release-only Settings window-resize frame profile"]
fn settings_window_resize_frame_profile() {
    const FRAMES: u32 = 240;

    let theme = glass_settings_theme();
    let mut buffer = PixelBuffer::new(920, 900);
    let mut settings = appearance_surface(&theme, &mut buffer);
    open_appearance_resource_lists(&mut settings);
    settings.surface_role_changed(mesh_core_wayland::SurfaceRole::Window);
    let paint = |settings: &mut FrontendSurfaceComponent, step: u32| {
        // A triangle wave, so widths repeat only across the two directions.
        let offset = 60 - (step % 120).abs_diff(60);
        let (width, height) = (920 + offset * 5, 700 + offset * 3);
        let mut buffer = PixelBuffer::new(width, height);
        settings.invalidate_surface_config();
        let started = thread_cpu_time();
        settings
            .paint_raster(
                &theme,
                SurfaceExtent::unpadded(width, height).bound_by_compositor(true),
                &mut buffer,
                1.0,
            )
            .unwrap();
        thread_cpu_time() - started
    };
    for step in 0..10 {
        paint(&mut settings, step);
    }
    settings.set_profiling_enabled(true);
    let _ = settings.take_profiling_records();
    let mut frames = (0..FRAMES)
        .map(|step| paint(&mut settings, step))
        .collect::<Vec<_>>();
    let records = settings.take_profiling_records();
    frames.sort_unstable();
    println!(
        "MESH_PERF metric=settings_resize_frame_cpu_ms value={:.4} p90={:.4}",
        percentile(&frames, 0.5).as_secs_f64() * 1000.0,
        percentile(&frames, 0.9).as_secs_f64() * 1000.0,
    );
    super::navigation_profile::dump_stages("settings window resize", records, FRAMES);
}

/// Scheduler-accounted CPU time, so a loaded machine's waits stay out.
fn thread_cpu_time() -> Duration {
    std::fs::read_to_string("/proc/thread-self/schedstat")
        .ok()
        .and_then(|stat| stat.split_whitespace().next()?.parse().ok())
        .map_or(Duration::ZERO, Duration::from_nanos)
}

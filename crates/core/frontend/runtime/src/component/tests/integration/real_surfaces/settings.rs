use super::*;

#[test]
fn settings_audio_mute_controls_follow_locale_and_service_changes() {
    let theme = default_theme();
    let mut surface = real_frontend_module_component("@mesh/settings", audio_network_catalog());
    let mut locale = mesh_core_locale::LocaleEngine::from_snapshot(surface.locale.clone());
    surface
        .call_namespaced_handler("__mesh_embed__::@mesh/settings::showPage", &[serde_json::json!("audio")])
        .unwrap();
    let mut buffer = PixelBuffer::new(920, 900);
    for (language, muted, expected) in [
        ("en", false, "Mute"),
        ("sk", false, "Stlmiť"),
        ("sk", true, "Zrušiť stlmenie"),
        ("en", true, "Unmute"),
    ] {
        locale.set_locale(language);
        surface.locale_changed(&locale).unwrap();
        surface
            .handle_service_event(&ServiceEvent::Updated {
                service: "mesh.audio".into(),
                source_module: "@mesh/pipewire-audio".into(),
                payload: serde_json::json!({"available":true, "muted":muted, "percent":50}),
            })
            .unwrap();
        surface
            .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
            .unwrap();
        assert!(rendered_text(&surface).iter().any(|label| label == expected), "{expected}");
    }
}

#[test]
fn settings_audio_static_import_keeps_unrelated_page_generations_stable() {
    let theme = default_theme();
    let mut settings = real_frontend_module_component("@mesh/settings", audio_network_catalog());
    let source = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../../modules/frontend/settings/src/components/audio-page.mesh"
    ));
    let direct = source.to_owned();
    assert!(direct.contains("require(\"@mesh/audio/model\")"));
    std::sync::Arc::make_mut(&mut settings.frontend_catalog)
        .modules
        .get_mut("@mesh/settings")
        .unwrap()
        .compiled
        .local_components
        .insert("AudioPage".into(), parse_component(&direct).unwrap().into());
    let extent = SurfaceExtent::unpadded(920, 900);
    let mut buffer = PixelBuffer::new(920, 900);
    // Only the showing page is built, so the Audio page has to be the one showing
    // for its runtime to exist and observe the service.
    settings
        .call_namespaced_handler("__mesh_embed__::@mesh/settings::showPage", &[serde_json::json!("audio")])
        .unwrap();
    settings
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();
    let update = |settings: &mut FrontendSurfaceComponent, percent| {
        settings
            .handle_service_event(&ServiceEvent::Updated {
                service: "mesh.audio".into(),
                source_module: "@mesh/pipewire-audio".into(),
                payload: serde_json::json!({"percent": percent, "muted": false}),
            })
            .unwrap();
    };
    update(&mut settings, 10);
    settings
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();
    for _ in 0..2 {
        settings.invalidate_script_state();
        settings
            .paint_raster(&theme, extent, &mut buffer, 1.0)
            .unwrap();
    }
    let warm_hits = settings.component_memo_hit_count();
    settings.invalidate_script_state();
    settings
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();
    let baseline_hits = settings.component_memo_hit_count() - warm_hits;
    assert!(baseline_hits > 0);
    let before = {
        let runtimes = settings.runtimes.lock().unwrap();
        assert!(
            runtimes
                .iter()
                .any(|(key, runtime)| key.contains("AudioPage")
                    && runtime.script_ctx.has_tracked_fields_for_service("audio")),
            "audio page must observe the imported service"
        );
        runtimes
            .iter()
            .filter(|(key, _)| key.contains("/local:") && !key.contains("AudioPage"))
            .map(|(key, runtime)| {
                (
                    key.to_string(),
                    runtime.script_ctx.state().mutation_generation(),
                )
            })
            .collect::<std::collections::HashMap<_, _>>()
    };
    assert!(
        !before.keys().any(|key| key.contains("AppearancePage")),
        "pages that are not showing are not built: {before:?}"
    );
    update(&mut settings, 20);
    let runtimes = settings.runtimes.lock().unwrap();
    for (key, generation) in before {
        assert_eq!(
            runtimes
                .get(key.as_str())
                .unwrap()
                .script_ctx
                .state()
                .mutation_generation(),
            generation,
            "{key}"
        );
    }
    drop(runtimes);
    let hits = settings.component_memo_hit_count();
    settings.invalidate_script_state();
    settings
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();
    assert!(
        settings.component_memo_hit_count() - hits >= baseline_hits.saturating_sub(1),
        "unrelated pages should reuse their memoized trees; baseline {baseline_hits}, after audio {}",
        settings.component_memo_hit_count() - hits
    );
}

/// Other volume controls follow a drag only if the drag writes the volume, so
/// the Settings slider must not wait for release.
#[test]
fn settings_volume_slider_writes_while_dragging() {
    let theme = default_theme();
    let mut settings = real_frontend_module_component("@mesh/settings", audio_network_catalog());
    settings
        .call_namespaced_handler("__mesh_embed__::@mesh/settings::showPage", &[serde_json::json!("audio")])
        .unwrap();
    settings
        .handle_service_event(&ServiceEvent::Updated {
            service: "mesh.audio".into(),
            source_module: "@mesh/pipewire-audio".into(),
            payload: serde_json::json!({"available":true, "muted":false, "percent":50}),
        })
        .unwrap();
    let mut buffer = PixelBuffer::new(920, 900);
    settings
        .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
        .unwrap();
    let tree = settings
        .last_tree
        .take()
        .expect("rendered audio settings tree");
    let slider = first_node_with_class_token(&tree, "kit-slider-track")
        .and_then(|node| node.mesh_key())
        .expect("volume slider")
        .to_owned();
    let volume_writes = |requests: &[CoreRequest]| {
        requests
            .iter()
            .filter_map(|request| {
                service_request_parts(request)
                    .filter(|(service, method, _)| {
                        *service == "mesh.audio" && *method == "set_volume"
                    })
                    .map(|(_, _, args)| args["percent"].clone())
            })
            .collect::<Vec<_>>()
    };
    // The shell publishes each bound write back to every observer at once.
    for (value, expected) in [(37.4, vec![serde_json::json!(37)]), (37.2, Vec::new())] {
        let requests = settings
            .call_node_handler(&tree, &slider, "change", &[serde_json::json!(value)])
            .unwrap();
        assert_eq!(volume_writes(&requests), expected, "change to {value}");
        settings
            .handle_service_event(&ServiceEvent::Updated {
                service: "mesh.audio".into(),
                source_module: "@mesh/pipewire-audio".into(),
                payload: serde_json::json!({"available":true, "muted":false, "percent":37}),
            })
            .unwrap();
    }
}

#[test]
fn settings_page_title_keeps_its_full_line_box() {
    let theme = default_theme();
    let mut settings = real_frontend_module_component("@mesh/settings", audio_network_catalog());
    let mut buffer = PixelBuffer::new(920, 900);

    settings
        .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
        .unwrap();

    let tree = settings.last_tree.as_ref().expect("rendered settings tree");
    let title = first_node_with_class_token(tree, "kit-page-title").expect("settings page title");
    let required_height = title.computed_style.font_size * title.computed_style.line_height;

    assert!(
        title.layout.height + 0.5 >= required_height,
        "settings page title height {} should preserve its {}px line box (flex-shrink {})",
        title.layout.height,
        required_height,
        title.computed_style.flex_shrink
    );
}

#[test]
fn settings_wrapped_descriptions_expand_to_their_content() {
    let theme = default_theme();
    let mut settings = real_frontend_module_component("@mesh/settings", audio_network_catalog());
    let mut buffer = PixelBuffer::new(920, 900);

    settings
        .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
        .unwrap();

    settings
        .call_namespaced_handler("__mesh_embed__::@mesh/settings::showPage", &[serde_json::json!("audio")])
        .unwrap();
    settings
        .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
        .unwrap();

    let tree = settings
        .last_tree
        .as_ref()
        .expect("rendered audio settings tree");
    let audio_description = first_node_with_attr(
        tree,
        "content",
        "Control the active audio backend and default output.",
    )
    .expect("audio output description");
    assert!(
        (audio_description.layout.height - 22.0).abs() > 0.5,
        "audio description should use intrinsic height instead of the theme's fixed 22px height"
    );
    assert!(
        audio_description.layout.height > 0.0,
        "audio description should retain a visible line box, got {}",
        audio_description.layout.height
    );
}

#[test]
fn settings_tab_switch_resets_scroll_and_replaces_the_visible_page() {
    let theme = default_theme();
    let mut settings = real_frontend_module_component("@mesh/settings", audio_network_catalog());
    let mut buffer = PixelBuffer::new(920, 900);

    settings
        .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
        .unwrap();
    settings
        .call_namespaced_handler("__mesh_embed__::@mesh/settings::showPage", &[serde_json::json!("bluetooth")])
        .unwrap();
    settings
        .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
        .unwrap();

    let scroll_id = first_node_with_attr(
        settings
            .last_tree
            .as_ref()
            .expect("rendered Bluetooth tree"),
        "ref",
        "settings_scroll",
    )
    .map(|node| node.id)
    .expect("settings scroll node");
    settings.scroll_offsets.entry(scroll_id).or_default().y = 120.0;

    settings
        .call_namespaced_handler("__mesh_embed__::@mesh/settings::showPage", &[serde_json::json!("appearance")])
        .unwrap();
    assert_eq!(
        settings
            .scroll_offsets
            .get(&scroll_id)
            .map(|offset| offset.y),
        Some(0.0),
        "switching settings pages should reset the shared scroll container"
    );
    settings
        .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
        .unwrap();

    let command_text = settings
        .display_list_paint_commands()
        .iter()
        .filter_map(|command| match &command.node.content {
            mesh_core_render::display_list::DisplayPaintContent::Text(text) => {
                Some(text.text.as_ref())
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(
        command_text.contains(&"Mode"),
        "Appearance paint commands should be present after the switch"
    );
    assert!(
        !command_text.contains(&"My devices") && !command_text.contains(&"Nearby devices"),
        "Bluetooth page paint commands must be removed after switching to Appearance"
    );
}

#[test]
fn settings_scrollbar_is_conditional_on_overflow() {
    let theme = default_theme();
    let mut settings = real_frontend_module_component("@mesh/settings", audio_network_catalog());
    let mut buffer = PixelBuffer::new(920, 900);

    settings
        .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
        .unwrap();

    let tree = settings.last_tree.as_ref().expect("rendered settings tree");
    let scroll =
        first_node_with_attr(tree, "ref", "settings_scroll").expect("settings scroll container");
    assert_eq!(
        scroll.computed_style.overflow_y,
        mesh_core_elements::style::Overflow::Auto,
        "the settings scrollbar should appear only when its content overflows"
    );
}

fn count_class_token(node: &WidgetNode, token: &str) -> usize {
    usize::from(
        node.attributes
            .get(Prop::Class)
            .is_some_and(|classes| classes.split_whitespace().any(|class| class == token)),
    ) + node
        .children
        .iter()
        .map(|child| count_class_token(child, token))
        .sum::<usize>()
}

fn seed_large_settings_resource_catalog(settings: &mut FrontendSurfaceComponent) {
    let icon_themes = (0..240)
        .map(|index| {
            serde_json::json!({
                "id": format!("icon-theme-{index:03}"),
                "name": format!("Icon Theme {index:03}"),
                "inherits": ["hicolor"]
            })
        })
        .collect::<Vec<_>>();
    let font_families = (0..240)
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
fn settings_appearance_resource_lists_are_bounded() {
    let theme = default_theme();
    let mut settings =
        real_frontend_module_component("@mesh/settings", super::super::debug::settings_catalog());
    let mut buffer = PixelBuffer::new(920, 900);
    settings
        .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
        .unwrap();
    seed_large_settings_resource_catalog(&mut settings);
    settings
        .call_namespaced_handler("__mesh_embed__::@mesh/settings::showPage", &[serde_json::json!("appearance")])
        .unwrap();
    settings
        .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
        .unwrap();
    let appearance_tree = settings
        .last_tree
        .as_ref()
        .expect("rendered Appearance tree");
    assert_eq!(
        count_class_token(appearance_tree, "resource-option"),
        48,
        "Appearance should instantiate only one 24-row window per large resource catalog"
    );
}

#[test]
fn settings_appearance_resource_scroll_keeps_the_existing_tree() {
    let theme = default_theme();
    let mut settings =
        real_frontend_module_component("@mesh/settings", super::super::debug::settings_catalog());
    let mut buffer = PixelBuffer::new(920, 900);
    settings
        .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
        .unwrap();
    seed_large_settings_resource_catalog(&mut settings);
    settings
        .call_namespaced_handler("__mesh_embed__::@mesh/settings::showPage", &[serde_json::json!("appearance")])
        .unwrap();
    settings
        .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
        .unwrap();

    settings
        .call_namespaced_handler(
            "__mesh_embed__::@mesh/settings/local:AppearancePage::onToggleFonts",
            &[],
        )
        .unwrap();
    settings
        .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
        .unwrap();

    let tree = settings
        .last_tree
        .as_ref()
        .expect("rendered Appearance tree");
    let resource_list = first_node_with_class_token(tree, "resource-list")
        .expect("Appearance should contain a scrollable resource list");
    assert!(
        resource_list.resolved_scroll_metrics().max_y > 0.0,
        "the bounded resource list should still have scrollable overflow"
    );
    let scroll_id = resource_list.id;
    settings.scroll_offsets.insert(
        scroll_id,
        mesh_core_interaction::ScrollOffsetState { x: 0.0, y: 120.0 },
    );
    settings.invalidate(ComponentDirtyFlags::PAINT | ComponentDirtyFlags::METRICS);
    settings
        .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
        .unwrap();

    let scrolled = settings
        .last_tree
        .as_ref()
        .expect("scrolled Appearance tree");
    assert_eq!(
        first_node_with_class_token(scrolled, "resource-list")
            .expect("resource list after scroll")
            .resolved_scroll_metrics()
            .y,
        120.0
    );
    assert!(
        settings
            .display_list_paint_commands()
            .iter()
            .any(|command| {
                matches!(
                    &command.node.content,
                    mesh_core_render::display_list::DisplayPaintContent::Text(text)
                        if text.text.starts_with("Icon Theme")
                )
            }),
        "scrolling Appearance should keep resource content in the retained display list"
    );
}

/// Nav items show their page name, so a tooltip would only repeat it and,
/// placed below the item, cover the next one; no part of the row has one.
#[test]
fn settings_nav_item_has_no_tooltip_over_its_visible_label() {
    let theme = default_theme();
    let mut settings = real_frontend_module_component("@mesh/settings", audio_network_catalog());
    let mut buffer = PixelBuffer::new(920, 900);

    settings
        .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
        .unwrap();

    let tree = settings.last_tree.as_ref().expect("rendered settings tree");
    let nav_item = first_node_with_class_token(tree, "settings-nav-item").expect("nav item");
    let title = first_node_with_class_token(nav_item, "nav-title").expect("nav title");
    let icon = first_node_by_tag(nav_item, "icon").expect("nav icon");

    assert_eq!(
        title.attributes.get(Prop::Content).map(String::as_str),
        Some("Wi-Fi & Network")
    );
    for (label, node) in [("row", nav_item), ("title", title), ("icon", icon)] {
        let key = node.mesh_key().expect("mesh key").to_owned();
        assert_eq!(
            mesh_core_interaction::find_tooltip_text_by_key(tree, &key),
            None,
            "hovering the nav item's {label} should show no tooltip"
        );
    }
}

/// Cost of opening each Settings page: its `PrefsPage` effect builds the
/// page's rows and the surface rebuilds them.
#[test]
#[ignore = "release-only Settings page switch profile"]
fn settings_page_switch_profile() {
    let theme = default_theme();
    let mut settings = real_frontend_module_component("@mesh/settings", audio_network_catalog());
    let mut buffer = PixelBuffer::new(1100, 900);
    let extent = SurfaceExtent::unpadded(1100, 900);
    settings.paint_raster(&theme, extent, &mut buffer, 1.0).unwrap();
    let pages = [
        "Wifi", "Bluetooth", "Audio", "Display", "Keyboard", "Pointer", "Power", "Appearance",
        "Notifications", "Language", "Accessibility", "Apps", "Privacy", "Shell", "Users",
        "Device", "Advanced",
    ];
    for round in 0..2 {
        let mut report = Vec::new();
        for page in pages {
            let started = std::time::Instant::now();
            settings
                .call_namespaced_handler(&format!("__mesh_embed__::@mesh/settings::show{page}"), &[])
                .unwrap();
            let handled = started.elapsed().as_secs_f64() * 1000.0;
            // MESH_SETTINGS_STAGES=<page> prints that page's second-round stages.
            let stages = round == 1
                && std::env::var("MESH_SETTINGS_STAGES").is_ok_and(|wanted| wanted == page);
            settings.set_profiling_enabled(stages);
            let _ = settings.take_profiling_records();
            settings.paint_raster(&theme, extent, &mut buffer, 1.0).unwrap();
            let total = started.elapsed().as_secs_f64() * 1000.0;
            if stages {
                super::navigation_profile::dump_stages(page, settings.take_profiling_records(), 1);
            }
            fn failed(node: &WidgetNode) -> bool {
                node.attributes.get(Prop::Content).is_some_and(|text| text.contains("budget"))
                    || node.children.iter().any(failed)
            }
            let marker = if failed(settings.last_tree.as_ref().unwrap()) { " FAILED" } else { "" };
            report.push(format!("{page}={handled:.1}/{total:.1}{marker}"));
        }
        eprintln!("MESH_PERF settings_pages round={round} handler/total_ms {}", report.join(" "));
    }
}

/// Thread CPU of switching through the Settings pages, frames included until
/// the surface settles. The first two walks open each page for the first time
/// and warm the caches; `builds` and `instances` count template and component
/// builds in one further walk. `MESH_BENCH_ROUNDS` raises the number of walks.
#[test]
#[ignore = "release-only Settings page walk CPU profile"]
fn settings_page_walk_cpu_profile() {
    use super::super::component_memo::cpu_ns;
    use mesh_core_debug::ProfilingStage;

    let clock = mesh_core_scripting::clock::ManualClock::hold();
    let theme = default_theme();
    let mut settings = real_frontend_module_component("@mesh/settings", audio_network_catalog());
    let mut buffer = PixelBuffer::new(1100, 900);
    let extent = SurfaceExtent::unpadded(1100, 900);
    settings.paint_raster(&theme, extent, &mut buffer, 1.0).unwrap();
    let pages = [
        "bluetooth", "audio", "display", "keyboard", "pointer", "power", "appearance",
        "notifications", "language", "accessibility", "apps", "defaults", "startup", "privacy",
        "shell", "users", "device", "advanced", "diagnostics", "wifi",
    ];
    let rounds: u32 = std::env::var("MESH_BENCH_ROUNDS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(6);
    let mut walk = |settings: &mut FrontendSurfaceComponent, report: &mut dyn FnMut(&str, u64, u64, u32, Vec<_>)| {
        for page in pages {
            let start = cpu_ns();
            settings
                .call_namespaced_handler(
                    "__mesh_embed__::@mesh/settings::showPage",
                    &[serde_json::json!(page)],
                )
                .unwrap();
            settings.paint_raster(&theme, extent, &mut buffer, 1.0).unwrap();
            let first = cpu_ns() - start;
            let mut frames = 1;
            while settings.wants_render() && frames < 40 {
                clock.advance(std::time::Duration::from_millis(16));
                settings.paint_raster(&theme, extent, &mut buffer, 1.0).unwrap();
                frames += 1;
            }
            report(page, first, cpu_ns() - start, frames, settings.take_profiling_records());
        }
    };
    for _ in 0..2 {
        walk(&mut settings, &mut |_, _, _, _, _| {});
    }
    let (mut first_frames, mut totals) = (Vec::new(), Vec::new());
    for _ in 0..rounds {
        let (mut first_sum, mut total_sum) = (0, 0);
        walk(&mut settings, &mut |_, first, total, _, _| {
            first_sum += first;
            total_sum += total;
        });
        first_frames.push(first_sum);
        totals.push(total_sum);
    }
    first_frames.sort_unstable();
    totals.sort_unstable();
    settings.set_profiling_enabled(true);
    let mut counts = Vec::new();
    walk(&mut settings, &mut |page, _, _, frames, records| {
        let records: Vec<mesh_core_frontend_shell_adapter::ComponentProfilingRecord> = records;
        let count = |wanted: &dyn Fn(&str) -> bool| {
            records
                .iter()
                .filter(|record| {
                    record.stage == ProfilingStage::TreeBuild
                        && record.trigger_kind.as_deref().is_some_and(wanted)
                })
                .count()
        };
        counts.push(format!(
            "{page}:frames={frames},builds={},instances={}",
            count(&|kind| kind == "rebuild"),
            count(&|kind| kind.starts_with("attribution:component_instance")),
        ));
    });
    let ms = |ns: u64| ns as f64 / 1e6 / pages.len() as f64;
    eprintln!(
        "MESH_PERF metric=settings_page_walk rounds={rounds} per_page_ms first_frame min={:.3} median={:.3} settled min={:.3} median={:.3}",
        ms(first_frames[0]),
        ms(first_frames[first_frames.len() / 2]),
        ms(totals[0]),
        ms(totals[totals.len() / 2]),
    );
    eprintln!("MESH_PERF settings_page_walk {}", counts.join(" "));
}

/// The selected item's rim and shadow reach into the gap below it; it paints
/// above the next item so that item cannot cover them.
#[test]
fn settings_selected_nav_item_paints_above_its_neighbours() {
    let theme = default_theme();
    let mut settings = real_frontend_module_component("@mesh/settings", audio_network_catalog());
    let mut buffer = PixelBuffer::new(920, 900);
    settings
        .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
        .unwrap();
    fn find<'a>(node: &'a WidgetNode, found: &mut Vec<&'a WidgetNode>) {
        if node.class_tokens().iter().any(|class| class == "settings-navigation") {
            found.push(node);
        }
        for child in &node.children {
            find(child, found);
        }
    }
    let tree = settings.last_tree.as_ref().expect("rendered settings tree");
    let mut groups = Vec::new();
    find(tree, &mut groups);
    let (group, selected) = groups
        .iter()
        .find_map(|group| {
            group
                .children
                .iter()
                .position(|item| item.attributes.flag(Prop::Selected))
                .map(|index| (*group, index))
        })
        .expect("a selected nav item");
    let order = mesh_core_elements::paint_order_child_indices(group).unwrap_or_default();
    assert_eq!(
        order.last(),
        Some(&selected),
        "the selected item paints last in its group"
    );
}

#[test]
fn settings_pointer_groups_stack_inside_wide_and_narrow_outputs() {
    let theme = settings_material_theme(&default_theme());
    for width in [1280, 695] {
        let mut settings = real_frontend_module_component("@mesh/settings", audio_network_catalog());
        settings
            .call_namespaced_handler("__mesh_embed__::@mesh/settings::showPage", &[serde_json::json!("pointer")])
            .unwrap();
        let mut buffer = PixelBuffer::new(width, 880);
        settings
            .paint_raster(&theme, SurfaceExtent::unpadded(width, 880), &mut buffer, 1.0)
            .unwrap();
        fn collect<'a>(node: &'a WidgetNode, groups: &mut Vec<&'a WidgetNode>) {
            if count_class_token(node, "kit-group") == 1
                && first_node_with_class_token(node, "kit-group").is_some_and(|group| group.id == node.id)
            {
                groups.push(node);
                return;
            }
            for child in &node.children {
                collect(child, groups);
            }
        }
        let mut groups = Vec::new();
        collect(settings.last_tree.as_ref().unwrap(), &mut groups);
        groups.retain(|group| group.layout.height > 0.0);
        assert!(groups.len() >= 2, "mouse and touchpad groups");
        for group in &groups {
            assert!(group.layout.x + group.layout.width <= width as f32, "{:?}", group.layout);
        }
        for pair in groups.windows(2) {
            assert!(pair[1].layout.y >= pair[0].layout.y + pair[0].layout.height);
        }
    }
}

#[test]
fn settings_fits_a_narrower_configure_and_keeps_requesting_its_size() {
    let theme = default_theme();
    let mut settings = real_frontend_module_component("@mesh/settings", audio_network_catalog());
    let (width, height) = (695, 700);
    let mut buffer = PixelBuffer::new(width, height);
    settings
        .paint_raster(
            &theme,
            SurfaceExtent::unpadded(width, height),
            &mut buffer,
            1.0,
        )
        .unwrap();

    let tree = settings.last_tree.as_ref().expect("rendered settings tree");
    assert_eq!(tree.layout.width, width as f32);
    let pop_out = first_node_with_class_token(tree, "pop-out-button").expect("pop-out button");
    assert!(
        pop_out.layout.x + pop_out.layout.width <= width as f32,
        "the header actions must stay inside a configure narrower than 1280px: {:?}",
        pop_out.layout
    );
    assert_eq!(
        settings.requested_layout_size(),
        (1280, 880),
        "the surface keeps requesting its declared size so a wider output gets it back"
    );
}

/// The title of the one selected navigation tab.
fn active_page(settings: &FrontendSurfaceComponent) -> String {
    let selected = selected_nav_tabs(settings.last_tree.as_ref().expect("settings tree"));
    assert_eq!(selected.len(), 1);
    let mut texts = Vec::new();
    crate::component::testing::collect_text_content(selected[0], &mut texts);
    texts.swap_remove(0)
}

#[test]
fn settings_navigation_classes_and_language_options_derive_from_template_state() {
    let theme = default_theme();
    let mut settings = real_frontend_module_component("@mesh/settings", audio_network_catalog());
    let mut buffer = PixelBuffer::new(920, 900);
    settings
        .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
        .unwrap();
    assert!(active_page(&settings) == "Wi-Fi & Network");

    settings
        .call_namespaced_handler("__mesh_embed__::@mesh/settings::showPage", &[serde_json::json!("audio")])
        .unwrap();
    settings
        .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
        .unwrap();
    assert!(active_page(&settings) == "Sound");

    settings
        .call_namespaced_handler("__mesh_embed__::@mesh/settings::showPage", &[serde_json::json!("language")])
        .unwrap();
    settings
        .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
        .unwrap();
    assert!(active_page(&settings) == "Language & Time");
    let tree = settings.last_tree.as_ref().expect("settings tree");
    let locale = first_node_with_class_token(tree, "pref-choices")
        .expect("display language row");
    assert_eq!(
        count_class_token(locale, "pref-choice-active"),
        1,
        "exactly one of the English/Slovak options is marked active"
    );
}

#[test]
fn settings_pages_render_their_template_conditionals_without_errors() {
    let theme = default_theme();
    let mut settings =
        real_frontend_module_component("@mesh/settings", super::super::debug::settings_catalog());
    let mut buffer = PixelBuffer::new(920, 900);
    for page in [
        "wifi",
        "audio",
        "bluetooth",
        "appearance",
        "device",
        "advanced",
    ] {
        settings
            .call_namespaced_handler("__mesh_embed__::@mesh/settings::showPage", &[serde_json::json!(page)])
            .unwrap();
        settings
            .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
            .unwrap();
    }
    let diagnostics = settings.diagnostics.as_ref().expect("diagnostics handle");
    let script_errors: Vec<_> = diagnostics
        .active_issues()
        .into_iter()
        .filter(|issue| issue.message.contains("script error"))
        .map(|issue| issue.message)
        .collect();
    assert!(
        script_errors.is_empty(),
        "every page's {{#if}} / class: / style: bindings should evaluate: {script_errors:#?}"
    );
    let tree = settings.last_tree.as_ref().expect("settings tree");
    assert!(
        count_class_token(tree, "kit-empty") + count_class_token(tree, "kit-row")
            > 0,
        "the advanced page shows either its rows or their empty states"
    );
}

#[test]
fn settings_preference_pages_render_without_script_errors() {
    let theme = default_theme();
    let mut settings =
        real_frontend_module_component("@mesh/settings", super::super::debug::settings_catalog());
    let mut buffer = PixelBuffer::new(920, 900);
    for page in [
        "display",
        "pointer",
        "power",
        "notifications",
        "language",
        "accessibility",
        "apps",
        "privacy",
        "shell",
        "users",
    ] {
        settings
            .call_namespaced_handler("__mesh_embed__::@mesh/settings::showPage", &[serde_json::json!(page)])
            .unwrap();
        settings
            .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
            .unwrap();
        let diagnostics = settings.diagnostics.as_ref().expect("diagnostics handle");
        let script_errors: Vec<_> = diagnostics
            .active_issues()
            .into_iter()
            .filter(|issue| issue.message.contains("script error"))
            .map(|issue| issue.message)
            .collect();
        assert!(
            script_errors.is_empty(),
            "{page}: preference page scripts and bindings should evaluate: {script_errors:#?}"
        );
        let tree = settings.last_tree.as_ref().expect("settings tree");
        assert!(
            count_class_token(tree, "kit-group") > 0,
            "{page}: the page renders at least one section"
        );
    }
}

#[test]
fn notification_duration_slider_reads_and_writes_the_provider_setting() {
    let provider = "@mesh/freedesktop-notifications";
    let commit = |with_provider: bool| {
        let mut settings = real_frontend_module_component(
            "@mesh/settings",
            super::super::debug::settings_catalog(),
        );
        settings
            .handle_service_event(&ServiceEvent::Updated {
                service: "mesh.settings".into(),
                source_module: "@mesh/shell".into(),
                payload: serde_json::json!({"namespaces":{(provider):{"timeout_seconds":11}}}),
            })
            .unwrap();
        // Provider settings are writable only while the provider runs in the
        // shell, which the page learns from its published state.
        if with_provider {
            settings
                .handle_service_event(&ServiceEvent::Updated {
                    service: "mesh.notifications".into(),
                    source_module: provider.into(),
                    payload: serde_json::json!({
                        "available": true, "notifications": [], "dnd": false, "dnd_until": 0
                    }),
                })
                .unwrap();
        }
        settings
            .call_namespaced_handler("__mesh_embed__::@mesh/settings::showPage", &[serde_json::json!("notifications")])
            .unwrap();
        settings
            .paint_raster(
                &default_theme(),
                SurfaceExtent::unpadded(920, 900),
                &mut PixelBuffer::new(920, 900),
                1.0,
            )
            .unwrap();
        let slider = first_node_with_attr(
            settings.last_tree.as_ref().unwrap(),
            "aria-label",
            "Banner duration",
        )
        .unwrap();
        let value: f32 = slider.attributes.get_by_name("value").unwrap().parse().unwrap();
        assert_eq!(value, 11.0);
        let release = slider.event_handlers["release"].clone();
        let requests = settings
            .call_handler_target(&release, &[serde_json::json!({ "value": 12 })])
            .unwrap();
        (requests, rendered_text(&settings))
    };

    let (requests, _) = commit(true);
    let [
        CoreRequest::ServiceCall {
            interface,
            command,
            payload,
            ..
        },
    ] = requests.as_slice()
    else {
        panic!("expected a provider setting request, got {requests:?}");
    };
    assert_eq!(interface, "mesh.settings");
    assert_eq!(command, "set_provider_setting");
    assert_eq!(
        payload,
        &serde_json::json!({"module_id":provider,"field":"timeout_seconds","value":12})
    );

    let (requests, text) = commit(false);
    assert!(
        requests.is_empty(),
        "without a notifications provider core would reject the write: {requests:?}"
    );
    assert!(
        text.iter()
            .any(|line| line == "This shell does not show notifications"),
        "{text:?}"
    );
}

#[test]
fn reduce_transparency_switch_uses_a_separate_token_layer_and_recovers_legacy_strength() {
    use serde_json::{Value, json};

    const PANEL: &str = "@mesh/glass-material.glass.backdrop.panel";
    const LENS: &str = "@mesh/glass-material.glass.backdrop.lens";
    let theme = default_theme();
    let mut settings =
        real_frontend_module_component("@mesh/settings", super::super::debug::settings_catalog());
    let mut buffer = PixelBuffer::new(920, 900);
    let extent = SurfaceExtent::unpadded(920, 900);
    settings
        .call_namespaced_handler("__mesh_embed__::@mesh/settings::showPage", &[serde_json::json!("accessibility")])
        .unwrap();
    settings
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();

    let mut toggle = |namespaces: Value| {
        settings
            .handle_service_event(&ServiceEvent::Updated {
                service: "mesh.settings".into(),
                source_module: "@mesh/shell".into(),
                payload: json!({"namespaces": namespaces}),
            })
            .unwrap();
        settings.paint_raster(&theme, extent, &mut buffer, 1.0).unwrap();
        let widget = first_node_with_attr(
            settings.last_tree.as_ref().unwrap(),
            "aria-label",
            "Reduce transparency",
        )
        .expect("Reduce transparency switch");
        let click = widget.event_handlers.get("click").unwrap().clone();
        let requests = settings.call_handler_target(&click, &[]).unwrap();
        let [CoreRequest::ServiceCall { interface, command, payload, .. }] = requests.as_slice()
        else {
            panic!("expected a single theme transaction, got {requests:?}");
        };
        assert_eq!(interface, "mesh.theme");
        assert_eq!(command, "set_tokens");
        payload.clone()
    };

    let on = toggle(json!({"shell": {"theme": {"tokens": {
        PANEL: "blur(19px)", LENS: "none"
    }}}}));
    assert_eq!(on["layer"], "accessibility");
    assert_eq!(on["tokens"][PANEL], "none");
    let off = toggle(json!({"shell": {"theme": {
        "tokens": {PANEL: "blur(21px)", LENS: "none"},
        "accessibility_tokens": on["tokens"],
    }}}));
    assert_eq!(off["layer"], "accessibility");
    assert_eq!(off["tokens"][PANEL], Value::Null);
    assert_eq!(off["tokens"][LENS], Value::Null);

    let mut legacy_tokens = on["tokens"].clone();
    legacy_tokens["glass.strength.blur"] = json!(50);
    legacy_tokens["glass.strength.liquid"] = json!(25);
    legacy_tokens[LENS] = json!("refract(3px 2px)");
    let migrated = toggle(json!({
        "shell": {"theme": {"tokens": legacy_tokens}},
        "@mesh/settings": {"props": {"global": {"reduce_transparency": true}}},
    }));
    assert!(migrated.get("layer").is_none_or(Value::is_null));
    assert_eq!(
        migrated["tokens"][PANEL],
        "blur(16px) refract(5.5px 5.5px circle) dispersion(0.6px) reflection(0.18)"
    );
    assert!(!migrated["tokens"].as_object().unwrap().contains_key(LENS));
}

#[test]
fn appearance_theme_cards_stack_their_preview_above_the_label() {
    // Shipped themes lay buttons out as rows; the card must still give its
    // preview the full card width rather than squeezing it beside the label.
    let mut theme = default_theme();
    theme
        .defaults_mut()
        .components
        .entry("button".into())
        .or_default()
        .insert("flex-direction".into(), "row".into());
    let mut settings = real_frontend_module_component("@mesh/settings", audio_network_catalog());
    let mut buffer = PixelBuffer::new(920, 900);
    settings
        .call_namespaced_handler("__mesh_embed__::@mesh/settings::showPage", &[serde_json::json!("appearance")])
        .unwrap();
    settings
        .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
        .unwrap();

    let tree = settings
        .last_tree
        .as_ref()
        .expect("rendered appearance tree");
    let card = first_node_with_class_token(tree, "theme-option").expect("theme card");
    let preview = first_node_with_class_token(card, "theme-preview").expect("theme preview");
    let copy = first_node_with_class_token(card, "theme-option-copy").expect("theme copy");

    assert!(
        preview.layout.width + 1.0 >= copy.layout.width
            && preview.layout.width >= card.layout.width * 0.8,
        "preview {:?} should span the card {:?} like its label {:?}",
        preview.layout,
        card.layout,
        copy.layout
    );
    assert!(
        copy.layout.y >= preview.layout.y + preview.layout.height,
        "label {:?} should sit below the preview {:?}",
        copy.layout,
        preview.layout
    );
}

#[test]
fn clicking_a_theme_card_repaints_settings_in_the_new_theme_in_one_frame() {
    let theme = settings_material_theme(&default_theme());
    let mut settings = real_frontend_module_component("@mesh/settings", audio_network_catalog());
    let mut buffer = PixelBuffer::new(920, 900);
    let extent = SurfaceExtent::unpadded(920, 900);
    settings
        .call_namespaced_handler("__mesh_embed__::@mesh/settings::showPage", &[serde_json::json!("appearance")])
        .unwrap();
    for _ in 0..8 {
        settings
            .paint_raster(&theme, extent, &mut buffer, 1.0)
            .unwrap();
    }

    let (x, y) = {
        let tree = settings.last_tree.as_ref().unwrap();
        let card = first_node_with_class_token(tree, "theme-option").expect("theme card");
        (
            card.layout.x + card.layout.width / 2.0,
            card.layout.y + card.layout.height / 2.0,
        )
    };
    settings
        .handle_input(&theme, 920, 900, ComponentInput::PointerMove { x, y })
        .unwrap();
    settings
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();
    for pressed in [true, false] {
        settings
            .handle_input(
                &theme,
                920,
                900,
                ComponentInput::PointerButton {
                    x,
                    y,
                    button: 0x110,
                    pressed,
                },
            )
            .unwrap();
    }

    // The shell applies the picked theme and broadcasts it before the next
    // frame of the clicked surface.
    let mut picked = theme.clone();
    picked.set_token(
        "color.surface-container-high",
        mesh_core_theme::TokenValue::String("#c00000".into()),
        mesh_core_theme::ThemeProvenance::BaseRecovery,
    );
    picked.set_token(
        "color.surface-container-low",
        mesh_core_theme::TokenValue::String("#c00000".into()),
        mesh_core_theme::ThemeProvenance::BaseRecovery,
    );
    picked.set_token(
        "glass.settings.surface",
        mesh_core_theme::TokenValue::String("linear-gradient(#c00000, #c00000)".into()),
        mesh_core_theme::ThemeProvenance::BaseRecovery,
    );
    let mut picked = settings_material_theme(&picked);
    for module in ["@mesh/glass-material", "@mesh/settings"] {
        if let Some(module) = picked.modules_mut().get_mut(module) {
            module.tokens.insert(
                "glass.settings.surface".into(),
                mesh_core_theme::TokenValue::String("linear-gradient(#c00000, #c00000)".into()),
            );
        }
    }
    settings.theme_changed().unwrap();
    settings
        .paint_raster(&picked, extent, &mut buffer, 1.0)
        .unwrap();

    let tree = settings.last_tree.as_ref().unwrap();
    let shell = first_node_with_class_token(tree, "settings-shell").expect("settings shell");
    let mesh_core_elements::style::BackgroundPaint::LinearGradient(gradient) =
        &shell.computed_style.background_paint
    else {
        panic!("settings surface must keep its theme gradient")
    };
    for color in [gradient.from, gradient.to] {
        assert_eq!((color.r, color.g, color.b), (0xc0, 0, 0));
        assert_eq!(color.a, 255);
    }
    let toolbar = first_node_with_class_token(tree, "settings-toolbar").unwrap();
    // The workspace padding just below the toolbar exposes the panel gradient.
    let (px, py) = (
        (shell.layout.x + shell.layout.width - 40.0) as u32,
        (toolbar.layout.y + toolbar.layout.height + 6.0) as u32,
    );
    let offset = ((py * buffer.width() + px) * 4) as usize;
    let pixel = &buffer.data()[offset..offset + 4];
    assert!(
        pixel[2] > 0 && pixel[0] == 0 && pixel[1] == 0 && pixel[3] > 0,
        "the frame after the click paints the picked palette: {pixel:?}"
    );
}

pub(super) fn settings_material_theme(pack: &mesh_core_theme::Theme) -> mesh_core_theme::Theme {
    crate::component::testing::module_material_theme(pack, "settings")
}

#[test]
fn settings_surfaces_follow_the_active_theme_material_policy() {
    let mut surfaces = Vec::new();
    for (name, stylesheet, window_radius) in [
        ("catppuccin-mocha", "theme.css", None),
        ("liquid-glass", "theme.css", Some(24.0)),
        ("nocturne", "theme.css", Some(26.0)),
        ("paper", "theme.css", Some(0.0)),
        ("tapedeck", "theme.css", Some(6.0)),
        ("bubblegum", "theme.css", Some(30.0)),
        ("frutiger-aero", "light.css", None),
        ("frutiger-aero", "dark.css", None),
    ] {
        let pack = shipped_theme_file(name, stylesheet);
        let theme = settings_material_theme(&pack);
        let mut settings =
            real_frontend_module_component("@mesh/settings", audio_network_catalog());
        let mut buffer = PixelBuffer::new(920, 900);
        settings
            .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
            .unwrap();
        let tree = settings.last_tree.as_ref().unwrap();
        let shell = first_node_with_class_token(tree, "settings-shell").unwrap();
        let sidebar = first_node_with_class_token(tree, "settings-sidebar").unwrap();
        let card = first_node_with_class_token(tree, "kit-group-list").unwrap();
        if let Some(radius) = window_radius {
            assert_eq!(shell.computed_style.border_radius.top_left, radius, "{name}");
            let toolbar = first_node_with_class_token(tree, "settings-toolbar").unwrap();
            let search = first_node_with_class_token(tree, "sidebar-search").unwrap();
            assert!(
                search.layout.y < sidebar.layout.y,
                "{name}: search belongs above navigation"
            );
            let toolbar_height = match name {
                "tapedeck" | "nocturne" => 36.0,
                _ => 48.0,
            };
            assert!(toolbar.layout.height >= toolbar_height, "{name}");
        }
        if name == "liquid-glass" {
            let mesh_core_elements::style::BackgroundPaint::LinearGradient(gradient) =
                &shell.computed_style.background_paint
            else {
                panic!("liquid-glass settings should have a dark glass panel");
            };
            // Opaque: an overlay surface cannot frost what lies beneath it,
            // so a translucent fill showed desktop widgets sharp (ce59ad3f).
            for stop in [gradient.from, gradient.to] {
                assert!(stop.r < 48);
                assert_eq!(stop.a, 255, "alpha {}", stop.a);
            }
            let glass = shell.computed_style.backdrop_filter;
            assert!(glass.blur_radius > 0.0, "the panel asks the compositor for blur");
            assert_eq!(glass.refract_curve, mesh_core_elements::VisualFilter::CIRCLE);
            let title = first_node_with_class_token(tree, "sidebar-title").unwrap();
            assert!(
                title.computed_style.color.r > 230,
                "settings text must be light against the dark glass"
            );
        }
        assert_eq!(shell.computed_style.background_color.a, 0);
        assert_ne!(
            shell.computed_style.background_paint,
            mesh_core_elements::style::BackgroundPaint::None
        );
        if name != "liquid-glass" {
            assert_eq!(shell.computed_style.backdrop_filter.blur_radius, 0.0, "{name}");
        }
        let alpha = |node: &WidgetNode| node.computed_style.background_color.a;
        if name == "liquid-glass" {
            assert!((1..255).contains(&alpha(sidebar)));
            assert!(alpha(card) < 255);
        } else {
            assert_eq!(alpha(sidebar), 255, "{name} uses a solid sidebar");
            // A theme fills its groups through `--glass-settings-group-fill`
            // or leaves them unboxed on the window.
            assert!(matches!(alpha(card), 0 | 255), "{name} never tints its groups");
        }
        surfaces.push(shell.computed_style.background_paint.clone());
        if let Some(dir) = std::env::var_os("MESH_SETTINGS_PREVIEW_DIR") {
            let dir = PathBuf::from(dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join(format!("settings-{name}-{stylesheet}-920x900.bgra")),
                buffer.data(),
            )
            .unwrap();
        }
    }
    for pair in surfaces.windows(2) {
        assert_ne!(
            pair[0], pair[1],
            "settings must follow the selected palette"
        );
    }
}

fn is_nav_tab(node: &WidgetNode) -> bool {
    node.attributes.get(Prop::Class).is_some_and(|class| {
        class
            .split_whitespace()
            .any(|part| part == "settings-nav-item")
    })
}

fn selected_nav_tabs(tree: &WidgetNode) -> Vec<&WidgetNode> {
    fn collect<'a>(node: &'a WidgetNode, out: &mut Vec<&'a WidgetNode>) {
        if is_nav_tab(node) && node.accessibility.state.selected {
            out.push(node);
        }
        for child in &node.children {
            collect(child, out);
        }
    }
    let mut out = Vec::new();
    collect(tree, &mut out);
    out
}

/// The navigation is one Tab stop: arrows move between its tabs and show
/// each page, Tab leaves it for the page, and Shift+Tab comes back to the
/// page's own tab.
#[test]
fn settings_navigation_is_one_tab_stop_with_arrow_keys_inside() {
    let theme = default_theme();
    let mut settings = real_frontend_module_component("@mesh/settings", audio_network_catalog());
    let mut buffer = PixelBuffer::new(920, 900);
    let mut paint = |settings: &mut FrontendSurfaceComponent| {
        settings
            .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
            .unwrap();
    };
    let key_theme = default_theme();
    let key = |settings: &mut FrontendSurfaceComponent, key: &str, shift: bool| {
        settings
            .handle_input(
                &key_theme,
                920,
                900,
                ComponentInput::KeyPressed {
                    key: key.into(),
                    modifiers: KeyModifiers {
                        shift,
                        ..Default::default()
                    },
                },
            )
            .unwrap();
    };
    let focused_class = |settings: &FrontendSurfaceComponent| {
        let tree = settings.last_tree.as_ref().unwrap();
        let key = settings.focused_key.as_deref().expect("focus");
        let node = mesh_core_interaction::find_node_by_key(tree, key).unwrap();
        (
            node.attributes
                .get(Prop::Class)
                .cloned()
                .unwrap_or_default(),
            node.tag.clone(),
        )
    };
    paint(&mut settings);
    let tree = settings.last_tree.as_ref().unwrap();
    let traversal = mesh_core_interaction::collect_focus_traversal(tree);
    let nav_stops = traversal
        .iter()
        .filter(|key| {
            mesh_core_interaction::find_node_by_key(tree, key).is_some_and(|node| is_nav_tab(node))
        })
        .count();
    assert_eq!(
        nav_stops, 1,
        "the navigation is one Tab stop: {traversal:?}"
    );

    let wifi = selected_nav_tabs(tree)[0].mesh_key().unwrap().to_owned();
    settings.focused_key = Some(wifi);
    key(&mut settings, "ArrowDown", false);
    paint(&mut settings);
    assert!(active_page(&settings) == "Bluetooth");
    assert!(focused_class(&settings).0.contains("settings-nav-item"));
    let bluetooth_tab = settings.focused_key.clone();
    let tree = settings.last_tree.as_ref().unwrap();
    let tab =
        mesh_core_interaction::find_node_by_key(tree, bluetooth_tab.as_deref().unwrap()).unwrap();
    let scroll = first_node_with_class_token(tree, "sidebar-scroll").unwrap();
    let ring = tab.computed_style.outline.extent();
    assert!(ring > 0.0, "keyboard navigation paints a focus ring");
    assert!(
        tab.layout.x - ring >= scroll.layout.x
            && tab.layout.x + tab.layout.width + ring <= scroll.layout.x + scroll.layout.width,
        "focus ring must fit inside the scroll viewport: {:?}, ring {ring}, viewport {:?}",
        tab.layout,
        scroll.layout
    );

    key(&mut settings, "Tab", false);
    paint(&mut settings);
    let (class, tag) = focused_class(&settings);
    assert!(
        !class.contains("settings-nav-item"),
        "Tab leaves the navigation for the page, got {tag} {class:?}"
    );

    key(&mut settings, "Tab", true);
    paint(&mut settings);
    assert_eq!(
        settings.focused_key, bluetooth_tab,
        "Shift+Tab returns to the shown page's tab"
    );

    key(&mut settings, "End", false);
    paint(&mut settings);
    assert!(active_page(&settings) == "About");
    key(&mut settings, "ArrowDown", false);
    paint(&mut settings);
    assert!(active_page(&settings) == "Wi-Fi & Network", "arrows wrap");
}

#[test]
fn appearance_base_size_control_emits_a_validated_theme_request() {
    let theme = default_theme();
    let mut settings =
        real_frontend_module_component("@mesh/settings", super::super::debug::settings_catalog());
    let mut buffer = PixelBuffer::new(920, 900);
    settings
        .call_namespaced_handler("__mesh_embed__::@mesh/settings::showPage", &[serde_json::json!("appearance")])
        .unwrap();
    settings
        .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
        .unwrap();
    let requests = settings
        .call_namespaced_handler(
            "__mesh_embed__::@mesh/settings/local:AppearancePage::onBaseSizeCommit",
            &[serde_json::json!(21)],
        )
        .unwrap();
    assert!(
        requests.iter().any(|request| matches!(request,
            CoreRequest::ServiceCall { interface, command, payload, .. }
            if interface == "mesh.theme" && command == "set_font_size" && payload["size"] == 21
        )),
        "{requests:?}"
    );
    let requests = settings
        .call_namespaced_handler(
            "__mesh_embed__::@mesh/settings/local:AppearancePage::onShellScaleCommit",
            &[serde_json::json!(150)],
        )
        .unwrap();
    assert!(requests.iter().any(|request| matches!(request,
        CoreRequest::ServiceCall { interface, command, payload, .. }
        if interface == "mesh.theme" && command == "set_shell_scale" && payload["scale"] == 150
    )), "{requests:?}");
}

fn subtree_size(node: &WidgetNode) -> usize {
    1 + node.children.iter().map(subtree_size).sum::<usize>()
}

/// Node counts under each page slot of the real Settings surface, hidden or not.
fn page_slot_sizes(node: &WidgetNode, out: &mut Vec<(bool, usize)>) {
    let is_slot = node
        .attributes
        .get(Prop::Class)
        .is_some_and(|classes| classes.split_whitespace().any(|class| class == "settings-page-slot"));
    if is_slot {
        let hidden = node.attributes.get(Prop::Hidden).is_some_and(|value| value == "true");
        out.push((hidden, subtree_size(node)));
        return;
    }
    for child in &node.children {
        page_slot_sizes(child, out);
    }
}

/// Run with
/// `cargo test -p mesh-core-frontend-runtime --lib settings_hidden_pages_profile -- --ignored --nocapture`
/// (add `--profile profiling` for release-equivalent timings).
#[test]
#[ignore = "measurement, not a gate"]
fn settings_hidden_pages_profile() {
    let theme = default_theme();
    let extent = SurfaceExtent::unpadded(920, 900);
    let started = std::time::Instant::now();
    let mut settings = real_frontend_module_component("@mesh/settings", audio_network_catalog());
    let construct_ms = started.elapsed().as_secs_f64() * 1e3;
    let mut buffer = PixelBuffer::new(920, 900);
    let started = std::time::Instant::now();
    settings.paint_raster(&theme, extent, &mut buffer, 1.0).unwrap();
    let first_paint_ms = started.elapsed().as_secs_f64() * 1e3;

    let tree = settings.last_tree.as_ref().unwrap();
    let mut slots = Vec::new();
    page_slot_sizes(tree, &mut slots);
    let total = subtree_size(tree);
    let hidden_nodes: usize = slots.iter().filter(|(hidden, _)| *hidden).map(|(_, size)| size).sum();
    let visible_nodes: usize = slots.iter().filter(|(hidden, _)| !*hidden).map(|(_, size)| size).sum();
    let runtimes = settings.runtimes.lock().unwrap().len();
    println!(
        "settings: construct {construct_ms:.1} ms, first paint {first_paint_ms:.1} ms, \
         {total} nodes ({visible_nodes} in the shown page, {hidden_nodes} in {} hidden pages), \
         {runtimes} component runtimes, slots {slots:?}",
        slots.iter().filter(|(hidden, _)| *hidden).count()
    );

    let mut switches = Vec::new();
    for page in ["Audio", "Bluetooth", "Appearance", "Device", "Keyboard", "Advanced", "Wifi"] {
        settings
            .call_namespaced_handler(&format!("__mesh_embed__::@mesh/settings::show{page}"), &[])
            .unwrap();
        let started = std::time::Instant::now();
        settings.paint_raster(&theme, extent, &mut buffer, 1.0).unwrap();
        let first = started.elapsed().as_secs_f64() * 1e3;
        let mut settle_ms = 0.0;
        while settings.wants_render() {
            let started = std::time::Instant::now();
            settings.paint_raster(&theme, extent, &mut buffer, 1.0).unwrap();
            settle_ms += started.elapsed().as_secs_f64() * 1e3;
            if settle_ms > 2_000.0 {
                break;
            }
        }
        switches.push(format!("{page} {first:.1}+{settle_ms:.1}"));
    }
    println!("settings: first switch to each page (paint ms + settle ms): {}", switches.join(", "));

    let mut repaint = Vec::new();
    for _ in 0..30 {
        settings.invalidate_script_state();
        let started = std::time::Instant::now();
        settings.paint_raster(&theme, extent, &mut buffer, 1.0).unwrap();
        repaint.push(started.elapsed().as_secs_f64() * 1e3);
    }
    repaint.sort_by(f64::total_cmp);
    println!(
        "settings: full-rebuild repaint ms min {:.2} median {:.2} max {:.2}",
        repaint[0],
        repaint[repaint.len() / 2],
        repaint[repaint.len() - 1]
    );
}

/// A pill-shaped control (`border-radius: 9999px`) is displayed clamped to its
/// box. A node rebuilt before layout used to read the unclamped radius as a new
/// target, so every full rebuild kept the surface asking for frames while a
/// 150 ms radius transition ran between two identical-looking shapes.
#[test]
fn full_rebuilds_and_page_switches_leave_the_settings_surface_idle() {
    let theme = default_theme();
    let extent = SurfaceExtent::unpadded(920, 900);
    let mut settings = real_frontend_module_component("@mesh/settings", audio_network_catalog());
    let mut buffer = PixelBuffer::new(920, 900);
    settings.paint_raster(&theme, extent, &mut buffer, 1.0).unwrap();
    let mut settle = |settings: &mut FrontendSurfaceComponent| {
        let mut frames = 0;
        while settings.wants_render() && frames < 60 {
            settings.paint_raster(&theme, extent, &mut buffer, 1.0).unwrap();
            frames += 1;
        }
        frames
    };
    assert!(settle(&mut settings) <= 1);

    settings.invalidate_script_state();
    settings.paint_raster(&theme, extent, &mut buffer, 1.0).unwrap();
    assert!(
        !settings.wants_render(),
        "a full rebuild must not start transitions between equal-looking styles"
    );

    for page in ["Audio", "Appearance", "Bluetooth", "Wifi"] {
        settings
            .call_namespaced_handler(&format!("__mesh_embed__::@mesh/settings::show{page}"), &[])
            .unwrap();
        settings.paint_raster(&theme, extent, &mut buffer, 1.0).unwrap();
        // A page switch may animate geometry that moved; no style
        // transition may start between equal-looking styles.
        assert!(
            !settings.transitions.has_active(std::time::Instant::now())
                && !settings.has_active_keyframe_animation,
            "switching to {page} must leave no style animating"
        );
    }
}

#[test]
fn settings_pages_never_render_the_missing_translation_marker() {
    let theme = default_theme();
    let mut settings =
        real_frontend_module_component("@mesh/settings", super::super::debug::settings_catalog());
    let mut buffer = PixelBuffer::new(920, 900);
    for page in [
        "wifi", "audio", "bluetooth", "appearance", "device", "keyboard",
        "advanced", "display", "pointer", "power", "notifications",
        "language", "accessibility", "apps", "privacy", "shell", "users",
    ] {
        settings
            .call_namespaced_handler("__mesh_embed__::@mesh/settings::showPage", &[serde_json::json!(page)])
            .unwrap();
        settings
            .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
            .unwrap();
        let mut texts = Vec::new();
        crate::component::testing::collect_text_content(settings.last_tree.as_ref().unwrap(), &mut texts);
        let marked: Vec<_> = texts.iter().filter(|text| text.contains("!!")).collect();
        assert!(marked.is_empty(), "{page}: untranslated text {marked:?}");
    }
}

#[test]
fn settings_detail_pages_render_service_data() {
    let theme = default_theme();
    let mut settings =
        real_frontend_module_component("@mesh/settings", super::super::debug::settings_catalog());
    let mut buffer = PixelBuffer::new(920, 900);
    let updates = [
        ("mesh.network-details", "@mesh/nmcli-network-details", serde_json::json!({
            "available": true,
            "connection": { "kind": "wifi", "name": "Home", "ssid": "Home", "bssid": "AA:BB:CC:DD:EE:FF", "frequency_mhz": 5180, "channel": 36,
                "band": "5 GHz", "security": "WPA2", "signal": 71, "rate_mbps": 866, "interface": "wlan0", "mac": "00:11:22:33:44:55",
                "ip4": "192.168.1.20/24", "gateway": "192.168.1.1", "dns": "1.1.1.1", "ip6": "", "mtu": 1500, "speed_mbps": 0 },
            "networks": [{ "ssid": "Home", "bssid": "AA:BB:CC:DD:EE:FF", "frequency_mhz": 5180, "channel": 36, "band": "5 GHz", "security": "WPA2", "signal": 71, "rate_mbps": 866, "saved": true, "active": true },
                { "ssid": "Cafe", "bssid": "11:22:33:44:55:66", "frequency_mhz": 2412, "channel": 1, "band": "2.4 GHz", "security": "Open", "signal": 40, "rate_mbps": 72, "saved": false, "active": false }],
            "saved": [{ "name": "Home", "uuid": "u1", "kind": "wifi", "autoconnect": true, "active": true }, { "name": "Work VPN", "uuid": "u2", "kind": "vpn", "autoconnect": false, "active": false }],
            "hotspot_active": false
        })),
        ("mesh.network", "@mesh/networkmanager-network", serde_json::json!({ "available": true, "wifi_enabled": true, "connectivity": "full", "kind": "wifi", "ssid": "Home", "signal": 71, "interface_name": "wlan0", "networks": [] })),
        ("mesh.bluetooth", "@mesh/bluetoothctl-bluetooth", serde_json::json!({
            "available": true, "powered": true, "scanning": false, "adapter_name": "desk", "adapter_address": "00:11:22:33:44:AA", "discoverable": false, "pairable": true,
            "paired_devices": [{ "id": "58:18:62:0B:47:84", "address": "58:18:62:0B:47:84", "name": "Headphones", "kind": "audio-headphones", "icon": "audio-headphones", "paired": true, "connected": true, "trusted": true, "blocked": false, "battery": 80, "rssi": 0, "vendor_id": "", "product_id": "" }],
            "nearby_devices": []
        })),
        ("mesh.hardware", "@mesh/sysfs-hardware", serde_json::json!({
            "available": true, "vendor": "ACME", "model": "X1", "product_version": "Pro", "bios_version": "1.0", "cpu_model": "Test CPU", "cpu_cores": 4, "cpu_threads": 8, "cpu_max_mhz": 4000,
            "memory_total_bytes": 17179869184u64, "memory_available_bytes": 8589934592u64, "swap_total_bytes": 1073741824u64, "swap_free_bytes": 1073741824u64,
            "gpus": ["Test GPU"], "disks": [{ "device": "/dev/sda1", "mount": "/", "filesystem": "ext4", "total_bytes": 500107862016u64, "used_bytes": 100021572403u64 }]
        })),
        ("mesh.audio-devices", "@mesh/wpctl-audio-devices", serde_json::json!({
            "available": true,
            "sinks": [{ "id": 51, "name": "Speakers", "default": true, "volume": 60, "muted": false }],
            "sources": [{ "id": 52, "name": "Mic", "default": true, "volume": 40, "muted": false }],
            "streams": [{ "id": 90, "name": "Player", "default": false, "volume": 100, "muted": false }]
        })),
    ];
    for (service, module, payload) in updates {
        settings
            .handle_service_event(&ServiceEvent::Updated { service: service.into(), source_module: module.into(), payload })
            .unwrap();
    }
    for (page, expected) in [
        ("wifi", "Cafe"),
        ("bluetooth", "Headphones"),
        ("device", "Test CPU"),
        ("audio", "Speakers"),
    ] {
        settings
            .call_namespaced_handler("__mesh_embed__::@mesh/settings::showPage", &[serde_json::json!(page)])
            .unwrap();
        settings
            .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
            .unwrap();
        let mut texts = Vec::new();
        crate::component::testing::collect_text_content(settings.last_tree.as_ref().unwrap(), &mut texts);
        let diagnostics = settings.diagnostics.as_ref().expect("diagnostics handle");
        let errors: Vec<_> = diagnostics.active_issues().into_iter().filter(|i| i.message.contains("script error")).map(|i| i.message).collect();
        assert!(errors.is_empty(), "{page}: {errors:#?}");
        assert!(texts.iter().any(|t| t.contains(expected)), "{page}: expected {expected:?} in {texts:?}");
        assert!(texts.iter().all(|t| !t.contains("!!")), "{page}: untranslated {texts:?}");
    }
}

#[test]
fn settings_idle_compilation_leaves_the_tree_and_runtimes_unmounted() {
    let settings = real_frontend_module_component("@mesh/settings", audio_network_catalog());
    let key = settings.large_luau_import().expect("large Settings import");
    let count = settings.runtimes.lock().unwrap().len();
    FrontendSurfaceComponent::prepare_luau_import(&settings.compiled, &key);
    assert!(settings.last_tree.is_none());
    assert_eq!(settings.runtimes.lock().unwrap().len(), count);
}

/// The navigation icons a hidden Settings resolves at idle are the keys its
/// first paint asks for: literal names at their authored size.
#[test]
fn settings_idle_icon_requests_cover_the_navigation() {
    let settings = real_frontend_module_component("@mesh/settings", audio_network_catalog());
    let requests = settings.literal_icon_requests();
    for name in ["wifi", "bluetooth", "audio-volume-high", "system-users", "window-close"] {
        assert!(
            requests.contains(&(name.to_string(), 16)),
            "{name} missing from {requests:?}"
        );
    }
    assert!(requests.iter().all(|(name, _)| !name.contains('{')));
}

#[test]
#[ignore = "release-only Settings first paint with a loaded catalog"]
fn settings_first_paint_profile() {
    use crate::component::testing::glass::{GlassCatalog, theme};
    use mesh_core_debug::allocation;

    assert!(!cfg!(debug_assertions));
    let theme = theme();
    let catalog = GlassCatalog::with_extra_modules(&["settings"]);
    let mut buffer = PixelBuffer::new(1100, 900);
    let extent = SurfaceExtent::unpadded(1100, 900);
    for run in 0..12 {
        let mut settings = catalog.mount("settings");
        settings.set_profiling_enabled(true);
        if run == 0 && std::env::var_os("MESH_PROFILE_PREPARE_IMPORT").is_some() {
            let start = std::time::Instant::now();
            let key = settings.large_luau_import().unwrap();
            FrontendSurfaceComponent::prepare_luau_import(&settings.compiled, &key);
            eprintln!("settings import preparation ms={:.3}", start.elapsed().as_secs_f64() * 1000.0);
        }
        let before = allocation::snapshot();
        let start = std::time::Instant::now();
        settings.paint_raster(&theme, extent, &mut buffer, 1.0).unwrap();
        let elapsed = start.elapsed();
        let allocated = allocation::profiling_available()
            .then(|| allocation::snapshot().saturating_delta(before).allocated_bytes);
        let labels = rendered_text(&settings);
        assert!(labels.iter().any(|label| label == "Appearance"), "{labels:?}");
        eprintln!(
            "settings first paint run={run} ms={:.3} allocated={allocated:?} nodes={}",
            elapsed.as_secs_f64() * 1000.0,
            subtree_size(settings.last_tree.as_ref().unwrap())
        );
        if run == 0 || run == 11 {
            super::navigation_profile::dump_stages("Settings", settings.take_profiling_records(), 1);
        }
    }
}

#[test]
fn settings_shell_layout_lists_installed_profiles() {
    let mut settings =
        real_frontend_module_component("@mesh/settings", super::super::debug::settings_catalog());
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(920, 900);
    for count in [2, 3] {
        settings
            .handle_service_event(&ServiceEvent::Updated {
                service: "mesh.packages".into(),
                source_module: "@mesh/shell".into(),
                payload: serde_json::json!({
                    "profiles": &["bubblegum", "glass", "paper"][..count],
                    "active_profile": "bubblegum",
                    "providers": {},
                    "modules": []
                }),
            })
            .unwrap();
        if count == 2 {
            settings
                .call_namespaced_handler("__mesh_embed__::@mesh/settings::showPage", &[serde_json::json!("shell")])
                .unwrap();
        }
        settings
            .paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0)
            .unwrap();
        let tree = settings.last_tree.as_ref().unwrap();
        assert_eq!(count_class_token(tree, "profile-choice"), count);
        assert_eq!(count_class_token(tree, "profile-choice-active"), 1);
    }
}

#[test]
fn settings_wallpaper_choices_expand_past_the_first_six() {
    let mut settings =
        real_frontend_module_component("@mesh/settings", super::super::debug::settings_catalog());
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(920, 900);
    let wallpapers = (0..7)
        .map(|i| serde_json::json!({
            "name": format!("Ribbon {i}"),
            "path": format!("/walls/{i}.jpg"),
            "thumbnail": format!("/walls/{i}.jpg"),
            "panorama": "", "color": ""
        }))
        .collect::<Vec<_>>();
    settings.handle_service_event(&ServiceEvent::Updated {
        service: "mesh.wallpapers".into(),
        source_module: "@mesh/wallpaper-directory".into(),
        payload: serde_json::json!({"available":true, "directory":"/walls", "wallpapers":wallpapers}),
    }).unwrap();
    for (handler, arguments, count) in [
        ("__mesh_embed__::@mesh/settings::showPage", vec![serde_json::json!("appearance")], 6),
        ("__mesh_embed__::@mesh/settings/local:AppearancePage::onShowMoreWallpapers", vec![], 7),
    ] {
        settings.call_namespaced_handler(handler, &arguments).unwrap();
        settings.paint_raster(&theme, SurfaceExtent::unpadded(920, 900), &mut buffer, 1.0).unwrap();
        assert_eq!(count_class_token(settings.last_tree.as_ref().unwrap(), "wallpaper-choice"), count);
    }
}

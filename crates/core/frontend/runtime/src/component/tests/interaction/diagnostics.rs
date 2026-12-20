use super::*;
use mesh_core_elements::Prop;
use std::fs;

#[test]
fn template_expression_failure_retains_node_value_while_siblings_update_and_clears_on_recovery() {
    let mut component = test_frontend_component(
        r#"
<template>
  <column>
    <text class="primary">{should_fail and explode() or label}</text>
    <text class="sibling">{counter}</text>
    <text class="other">{other_fail and explode_other() or "ok"}</text>
  </column>
</template>
<script lang="luau">
label = "healthy"
counter = 1
should_fail = false
other_fail = false

function explode()
    error("expression boom")
end

function explode_other()
    error("sibling boom")
end

function fail_and_tick()
    should_fail = true
    counter = 2
end

function fail_other()
    other_fail = true
end

function tick_while_failing()
    counter = 3
end

function recover_primary()
    should_fail = false
    label = "recovered"
end

function recover_other()
    other_fail = false
end
</script>
"#,
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(240, 80);

    component
        .paint_raster(&theme, SurfaceExtent::unpadded(240, 80), &mut buffer, 1.0)
        .unwrap();
    assert_eq!(rendered_text(&component), vec!["healthy", "1", "ok"]);

    component
        .call_namespaced_handler("fail_and_tick", &[])
        .unwrap();
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(240, 80), &mut buffer, 1.0)
        .unwrap();

    assert_eq!(
        rendered_text(&component),
        vec!["healthy", "2", "ok"],
        "a failing expression must retain its own node's prior value while healthy siblings update"
    );
    let diagnostics = component
        .diagnostics
        .as_ref()
        .expect("diagnostics handle")
        .clone();
    assert!(diagnostics.active_issues().iter().any(|issue| {
        issue.category == mesh_core_diagnostics::DiagnosticCategory::Template
            && issue.message.contains("expression boom")
            && issue.message.contains("last-known-good")
            && issue.source_path.is_some()
    }));

    // A second failing expression records its own diagnostic; healthy siblings keep updating.
    component.call_namespaced_handler("fail_other", &[]).unwrap();
    component
        .call_namespaced_handler("tick_while_failing", &[])
        .unwrap();
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(240, 80), &mut buffer, 1.0)
        .unwrap();
    assert_eq!(rendered_text(&component), vec!["healthy", "3", "ok"]);
    assert_eq!(
        diagnostics
            .active_issues()
            .iter()
            .filter(|issue| issue.category == mesh_core_diagnostics::DiagnosticCategory::Template)
            .count(),
        2
    );

    // Recovering the first expression clears only its diagnostic without clobbering the sibling failure.
    component
        .call_namespaced_handler("recover_primary", &[])
        .unwrap();
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(240, 80), &mut buffer, 1.0)
        .unwrap();
    assert_eq!(rendered_text(&component), vec!["recovered", "3", "ok"]);
    let active_template: Vec<_> = diagnostics
        .active_issues()
        .into_iter()
        .filter(|issue| issue.category == mesh_core_diagnostics::DiagnosticCategory::Template)
        .collect();
    assert_eq!(active_template.len(), 1);
    assert!(active_template[0].message.contains("sibling boom"));

    // Recovering the second expression clears the remaining diagnostic.
    component
        .call_namespaced_handler("recover_other", &[])
        .unwrap();
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(240, 80), &mut buffer, 1.0)
        .unwrap();
    assert_eq!(rendered_text(&component), vec!["recovered", "3", "ok"]);
    assert!(
        diagnostics
            .active_issues()
            .iter()
            .all(|issue| issue.category != mesh_core_diagnostics::DiagnosticCategory::Template)
    );
}

#[test]
fn first_mount_template_expression_failure_keeps_surface_and_healthy_siblings_mounted() {
    let mut component = test_frontend_component(
        r#"
<template>
  <surface>
    <row>
      <text class="broken">{should_fail and explode() or "fixed"}</text>
      <button class="settings-btn" onclick={press}><text>{btn_label}</text></button>
    </row>
  </surface>
</template>
<script lang="luau">
should_fail = true
btn_label = "Settings"
function explode()
    error("initial expression boom")
end
function press()
    btn_label = "Clicked"
end
function recover()
    should_fail = false
end
</script>
"#,
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(240, 40);

    component
        .paint_raster(&theme, SurfaceExtent::unpadded(240, 40), &mut buffer, 1.0)
        .unwrap();

    let tree = component.last_tree.as_ref().expect("surface tree");
    assert!(!tree.is_error_placeholder());
    assert_eq!(tree.tag, "surface");
    assert!(first_node_by_class(tree, "settings-btn").is_some());
    assert_eq!(rendered_text(&component), vec!["", "Settings"]);
    let diagnostics = component
        .diagnostics
        .as_ref()
        .expect("diagnostics handle")
        .clone();
    assert!(diagnostics.active_issues().iter().any(|issue| {
        issue.category == mesh_core_diagnostics::DiagnosticCategory::Template
            && issue.message.contains("initial expression boom")
    }));

    // Healthy sibling controls remain interactive and update live.
    component.call_namespaced_handler("press", &[]).unwrap();
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(240, 40), &mut buffer, 1.0)
        .unwrap();
    assert_eq!(rendered_text(&component), vec!["", "Clicked"]);

    // Recovering the failing expression renders its real value and clears the diagnostic.
    component.call_namespaced_handler("recover", &[]).unwrap();
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(240, 40), &mut buffer, 1.0)
        .unwrap();
    assert_eq!(rendered_text(&component), vec!["fixed", "Clicked"]);
    assert!(
        diagnostics
            .active_issues()
            .iter()
            .all(|issue| issue.category != mesh_core_diagnostics::DiagnosticCategory::Template)
    );
}

#[test]
fn frontend_runtime_initialization_failure_uses_bounded_placeholder_and_diagnostic() {
    let mut component = test_frontend_component(
        r#"
<template><text>unavailable</text></template>
<script lang="luau">
function init()
    error("init boom")
end
</script>
"#,
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(240, 40);

    component
        .paint_raster(&theme, SurfaceExtent::unpadded(240, 40), &mut buffer, 1.0)
        .unwrap();

    let tree = component.last_tree.as_ref().expect("placeholder tree");
    assert!(tree.is_error_placeholder());
    let diagnostics = component.diagnostics.as_ref().expect("diagnostics handle");
    assert!(diagnostics.active_issues().iter().any(|issue| {
        issue.category == mesh_core_diagnostics::DiagnosticCategory::Runtime
            && issue.message.contains("init boom")
            && issue.source_path.is_some()
    }));
}

#[test]
fn failing_handler_is_reported_once_and_does_not_clear_render_state() {
    let mut component = test_frontend_component(
        r#"
<template><box /></template>
<script lang="luau">
function onExplode()
    error("boom")
end
</script>
"#,
    );
    component.last_tree = Some(root_with(vec![event_node(
        "button",
        "root/0",
        0.0,
        0.0,
        80.0,
        24.0,
        &[("click", "onExplode")],
    )]));
    component.dirty = false;

    let first = component.call_namespaced_handler("onExplode", &[]);
    let second = component.call_namespaced_handler("onExplode", &[]);

    assert!(first.unwrap().is_empty());
    assert!(second.unwrap().is_empty());
    assert!(
        component.last_tree.is_some(),
        "last successfully rendered tree should remain available"
    );
    let diagnostics = component.diagnostics.as_ref().expect("diagnostics handle");
    assert_eq!(diagnostics.error_count(), 1);
    assert!(diagnostics.active_issues().iter().any(|issue| {
        issue.category == mesh_core_diagnostics::DiagnosticCategory::Script
            && issue.source_path.is_some()
            && issue.source_span.is_some()
    }));
    assert!(!component.wants_render());
}

#[test]
fn service_update_runs_on_render_before_rebuilding_tree() {
    let mut component = test_frontend_component_with_catalog(
        r#"
<template>
  <box title="{audio_tooltip}" />
</template>
<script lang="luau">
local audio_ok, audio = pcall(require, "mesh.audio@>=1.0")
if not audio_ok then audio = nil end

audio_tooltip = "Volume unavailable"

effect(function()
    if not audio_ok or not audio then
        audio_tooltip = "Audio service unavailable"
        return
    end
    audio_tooltip = string.format("Volume %d%%", math.floor(tonumber(audio.percent) or 0))
end)
</script>
"#,
        audio_network_catalog(),
        &["service.audio.read"],
    );

    let theme = default_theme();
    let mut buffer = PixelBuffer::new(240, 40);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(240, 40), &mut buffer, 1.0)
        .unwrap();
    component
        .handle_service_event(&ServiceEvent::Updated {
            service: "mesh.audio".into(),
            source_module: "@mesh/pipewire-audio".into(),
            payload: serde_json::json!({ "percent": 64, "muted": false }),
        })
        .unwrap();

    component
        .paint_raster(&theme, SurfaceExtent::unpadded(240, 40), &mut buffer, 1.0)
        .unwrap();

    assert_eq!(
        runtime_value(&component, "audio_tooltip"),
        Some(serde_json::json!("Volume 64%"))
    );
    let tree = component.last_tree.as_ref().unwrap();
    fn first_title(node: &WidgetNode) -> Option<&str> {
        node.attributes
            .get(Prop::Title)
            .map(String::as_str)
            .or_else(|| node.children.iter().find_map(first_title))
    }
    assert_eq!(first_title(tree), Some("Volume 64%"));
}

#[test]
fn raw_service_state_update_schedules_repaint_without_proxy_tracking() {
    let mut component = test_frontend_component_with_catalog(
        r#"
<template>
  <box title="{last_service_update.name}" />
</template>
<script lang="luau">
</script>
"#,
        InterfaceCatalog::default(),
        &["service.audio.read"],
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(240, 40);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(240, 40), &mut buffer, 1.0)
        .unwrap();
    component.dirty = false;

    component
        .handle_service_event(&ServiceEvent::Updated {
            service: "mesh.audio".into(),
            source_module: "@mesh/pipewire-audio".into(),
            payload: serde_json::json!({ "percent": 64, "muted": false }),
        })
        .unwrap();

    assert!(
        component.wants_render(),
        "raw ScriptState changes should schedule repaint even without proxy tracking"
    );
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(240, 40), &mut buffer, 1.0)
        .unwrap();
    let tree = component.last_tree.as_ref().unwrap();
    fn first_title(node: &WidgetNode) -> Option<&str> {
        node.attributes
            .get(Prop::Title)
            .map(String::as_str)
            .or_else(|| node.children.iter().find_map(first_title))
    }
    assert_eq!(first_title(tree), Some("audio"));
}

#[test]
fn service_update_does_not_dirty_a_component_that_reads_neither_it_nor_the_trace() {
    // Read capability is declared per module, so a component gets payloads for
    // every service its module may read. One that references none of them must
    // not be repainted by an unrelated 1 Hz poll.
    let mut component = test_frontend_component_with_catalog(
        r#"
<template>
  <box title="{label}" />
</template>
<script lang="luau">
label = "static"
</script>
"#,
        InterfaceCatalog::default(),
        &["service.audio.read"],
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(240, 40);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(240, 40), &mut buffer, 1.0)
        .unwrap();

    // The first payload arrives before any read set is known to be complete,
    // so it is still treated as observable.
    component
        .handle_service_event(&ServiceEvent::Updated {
            service: "mesh.audio".into(),
            source_module: "@mesh/pipewire-audio".into(),
            payload: serde_json::json!({ "percent": 64, "muted": false }),
        })
        .unwrap();
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(240, 40), &mut buffer, 1.0)
        .unwrap();
    component.dirty = false;

    component
        .handle_service_event(&ServiceEvent::Updated {
            service: "mesh.audio".into(),
            source_module: "@mesh/pipewire-audio".into(),
            payload: serde_json::json!({ "percent": 65, "muted": false }),
        })
        .unwrap();
    assert!(
        !component.wants_render(),
        "a service this component never reads must not schedule a repaint"
    );

    // The value is still installed, so a later first read sees current data.
    assert_eq!(
        runtime_value(&component, "audio"),
        Some(serde_json::json!({ "percent": 65, "muted": false }))
    );
}

#[test]
fn frontend_proxy_state_update_reaches_render_state() {
    let mut component = test_frontend_component_with_catalog(
        r#"
<template>
  <box title="{volumeLevel}" />
</template>
<script lang="luau">
local audio_ok, audio = pcall(require, "mesh.audio@>=1.0")
if not audio_ok then audio = nil end

volumeLevel = 0

effect(function()
    if not audio_ok or not audio then
        volumeLevel = 0
        return
    end
    volumeLevel = audio.state.percent or 0
end)
</script>
"#,
        audio_network_catalog(),
        &["service.audio.read"],
    );

    // Seed the component with an initial render (establishing service-field
    // tracking, as the real shell does via cached payloads at mount) before the
    // live service event flows in.
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(240, 40);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(240, 40), &mut buffer, 1.0)
        .unwrap();
    component
        .handle_service_event(&ServiceEvent::Updated {
            service: "mesh.audio".into(),
            source_module: "@mesh/pipewire-audio".into(),
            payload: serde_json::json!({ "percent": 73, "muted": false }),
        })
        .unwrap();
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(240, 40), &mut buffer, 1.0)
        .unwrap();

    assert_eq!(
        runtime_value(&component, "volumeLevel"),
        Some(serde_json::json!(73))
    );
    let tree = component.last_tree.as_ref().unwrap();
    fn first_title(node: &WidgetNode) -> Option<&str> {
        node.attributes
            .get(Prop::Title)
            .map(String::as_str)
            .or_else(|| node.children.iter().find_map(first_title))
    }
    assert_eq!(first_title(tree), Some("73"));
}

#[test]
fn frontend_proxy_state_read_tracks_repaint_invalidation() {
    let mut component = test_frontend_component_with_catalog(
        r#"
<template>
  <box title="{volumeLevel}" />
</template>
<script lang="luau">
local audio_ok, audio = pcall(require, "mesh.audio@>=1.0")
if not audio_ok then audio = nil end

volumeLevel = 0

effect(function()
    if audio_ok and audio then
        volumeLevel = audio.state.percent or 0
    end
end)
</script>
"#,
        audio_network_catalog(),
        &["service.audio.read"],
    );

    let theme = default_theme();
    let mut buffer = PixelBuffer::new(240, 40);
    component
        .handle_service_event(&ServiceEvent::Updated {
            service: "mesh.audio".into(),
            source_module: "@mesh/pipewire-audio".into(),
            payload: serde_json::json!({ "percent": 20, "muted": false }),
        })
        .unwrap();
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(240, 40), &mut buffer, 1.0)
        .unwrap();
    component.clear_runtime_dirty_states();
    component.dirty = false;
    component.reactive_effects_pending = false;

    {
        let runtimes = component.runtimes.lock().unwrap();
        let runtime = runtimes.get(component.id()).unwrap();
        assert!(
            runtime
                .script_ctx
                .tracked_fields_for_service("audio")
                .contains("percent"),
            "audio.state.percent should track percent for service invalidation"
        );
    }

    component
        .handle_service_event(&ServiceEvent::Updated {
            service: "mesh.audio".into(),
            source_module: "@mesh/pipewire-audio".into(),
            payload: serde_json::json!({ "percent": 35, "muted": false }),
        })
        .unwrap();

    assert!(
        component.wants_render(),
        "changing audio.state.percent should schedule a repaint"
    );
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(240, 40), &mut buffer, 1.0)
        .unwrap();
    assert_eq!(
        runtime_value(&component, "volumeLevel"),
        Some(serde_json::json!(35))
    );
}

#[test]
fn pcall_service_lookup_diagnostic_reaches_component_diagnostics() {
    let mut component = test_frontend_component(
        r#"
<template><box /></template>
<script lang="luau">
effect(function()
    pcall(require, "mesh.missing@>=1.0")
end)
</script>
"#,
    );

    let theme = default_theme();
    let mut buffer = PixelBuffer::new(240, 40);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(240, 40), &mut buffer, 1.0)
        .unwrap();

    let diagnostics = component.diagnostics.as_ref().expect("diagnostics handle");
    assert_eq!(diagnostics.error_count(), 1);
}

#[test]
fn missing_required_icon_degrades_module_without_unloading() {
    let component_source = r#"
<template>
  <box />
</template>
<script lang="luau">
</script>
"#;
    let component =
        test_frontend_component_with_required_icons(component_source, &["missing-proof"]);
    assert_eq!(component.id(), "@test/reactive-surface");
    assert!(component.visible);

    assert!(
        !component
            .record_missing_icon_diagnostic("missing-proof", vec!["material:no-such-icon".into()])
    );
    assert!(
        !component
            .record_missing_icon_diagnostic("missing-proof", vec!["material:not-present".into()])
    );

    let diagnostics = component.diagnostics.as_ref().expect("diagnostics handle");
    assert_eq!(diagnostics.error_count(), 0);
    assert!(matches!(
        diagnostics.health(),
        mesh_core_diagnostics::HealthStatus::Degraded(message)
            if message.contains("missing-proof")
    ));
    assert!(component.visible);
}

#[test]
fn deferred_icon_check_records_missing_icons_off_the_component() {
    let component_source = r#"
<template>
  <box />
</template>
<script lang="luau">
</script>
"#;
    let mut component =
        test_frontend_component_with_icon_check(component_source, &["missing-proof"], true);
    let diagnostics = component.diagnostics.clone().expect("diagnostics handle");
    assert_eq!(diagnostics.health(), mesh_core_diagnostics::HealthStatus::Healthy);

    let check = component
        .take_deferred_declared_icon_check()
        .expect("mount deferred the declared-icon check");
    std::thread::spawn(move || check.run()).join().unwrap();

    assert!(matches!(
        diagnostics.health(),
        mesh_core_diagnostics::HealthStatus::Degraded(message)
            if message.contains("missing-proof")
    ));
    assert!(component.take_deferred_declared_icon_check().is_none());
}

#[test]
fn icon_reliability_core_surfaces_proof() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../..")
        .canonicalize()
        .unwrap();
    let graph =
        mesh_core_module::package::load_authoring_snapshot(&root.join("config/module.json"))
            .unwrap();
    let icon_pack_id = graph
        .icon_pack_chain()
        .iter()
        .find(|module_id| module_id.as_str() == "@mesh/icons-material-symbols")
        .expect("the active graph must select the Material Symbols icon pack");
    let icon_pack = graph
        .module(icon_pack_id)
        .and_then(|module| module.manifest.mesh.icon_pack())
        .expect("the selected icon pack must have its canonical contribution");

    let inventory = [
        "audio-volume-muted",
        "audio-volume-low",
        "audio-volume-medium",
        "audio-volume-high",
        "network-wireless",
        "bluetooth",
        "settings",
        "weather-clear-night",
        "weather-clear",
        "battery-empty",
        "battery-caution",
        "battery-low",
        "battery-good",
        "battery-full",
    ];
    for semantic_name in inventory {
        assert!(
            icon_pack.mappings.contains_key(semantic_name),
            "{semantic_name} must be mapped in the canonical icon-pack contribution"
        );
    }

    let surface_manifests = [
        "brightness-widget",
        "volume-widget",
        "theme-widget",
        "battery-widget",
        "settings-widget",
    ]
    .map(|widget| root.join("modules/frontend").join(widget));
    for module_dir in surface_manifests {
        let loaded = mesh_core_module::manifest::load_canonical_manifest(&module_dir).unwrap();
        assert!(
            loaded
                .manifest
                .dependencies
                .icon_packs
                .required
                .contains(&"@mesh/icons-material-symbols".to_string()),
            "{} must declare its Material Symbols icon resource",
            loaded.manifest.package.id
        );
    }

    for path in [
        "modules/frontend/navigation-bar/src/main.mesh",
        "modules/frontend/volume-widget/src/main.mesh",
        "modules/frontend/settings-widget/src/main.mesh",
        "modules/frontend/theme-widget/src/main.mesh",
        "modules/frontend/battery-widget/src/main.mesh",
    ] {
        let source = fs::read_to_string(root.join(path)).unwrap();
        for line in source.lines().filter(|line| line.contains("<icon")) {
            assert!(
                !line.contains("material:"),
                "{path} contains pack-specific icon: {line}"
            );
            assert!(
                !line.contains("lucide:"),
                "{path} contains pack-specific icon: {line}"
            );
            assert!(
                !line.contains(".svg"),
                "{path} contains SVG path icon: {line}"
            );
            assert!(
                !line.contains(".png"),
                "{path} contains PNG path icon: {line}"
            );
        }
    }

    let mut svg_node = WidgetNode::new("icon");
    svg_node.attributes.insert(Prop::Name, "settings".into());
    svg_node.attributes.insert(Prop::Size, "18".into());
    svg_node.layout = LayoutRect {
        x: 0.0,
        y: 0.0,
        width: 18.0,
        height: 18.0,
    };
    // Painting reads the shared default registry without blocking. While a
    // parallel test holds it (painting, or replacing it as the Zenith
    // fixture does), the lookup goes to the resource worker and this frame
    // paints nothing; the shell repaints when the job completes, so do that.
    let paint_settled = |node: &WidgetNode, buffer: &mut mesh_core_render::PixelBuffer| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            mesh_core_render::paint_frontend_tree(node, buffer, 1.0, None);
            if buffer.data().chunks_exact(4).any(|px| px[3] > 0)
                || std::time::Instant::now() >= deadline
            {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
            mesh_core_render::poll_icon_resolution_jobs();
            mesh_core_render::poll_icon_raster_jobs();
        }
    };
    let mut svg_buffer = mesh_core_render::PixelBuffer::new(24, 24);
    paint_settled(&svg_node, &mut svg_buffer);
    assert!(svg_buffer.data().chunks_exact(4).any(|px| px[3] > 0));

    let td = tempfile::tempdir().unwrap();
    let raster_path = td.path().join("raster.bmp");
    fs::write(&raster_path, two_by_two_bmp()).unwrap();
    let mut raster_node = WidgetNode::new("icon");
    raster_node
        .attributes
        .insert(Prop::Src, raster_path.to_string_lossy().to_string());
    raster_node.layout = LayoutRect {
        x: 1.0,
        y: 1.0,
        width: 12.0,
        height: 10.0,
    };
    // A file icon paints nothing until the resource worker publishes it.
    let mut raster_buffer = mesh_core_render::PixelBuffer::new(20, 20);
    mesh_core_render::paint_frontend_tree(&raster_node, &mut raster_buffer, 1.0, None);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while mesh_core_render::icon_raster_jobs_pending() {
        mesh_core_render::poll_icon_raster_jobs();
        assert!(
            std::time::Instant::now() < deadline,
            "icon raster job never settled"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    mesh_core_render::paint_frontend_tree(&raster_node, &mut raster_buffer, 1.0, None);
    assert!(raster_buffer.data().chunks_exact(4).any(|px| px[3] > 0));

    let mut missing_node = WidgetNode::new("icon");
    missing_node
        .attributes
        .insert(Prop::Name, "missing-proof".into());
    missing_node.attributes.insert(Prop::Size, "18".into());
    missing_node.layout = LayoutRect {
        x: 2.0,
        y: 2.0,
        width: 18.0,
        height: 18.0,
    };
    let mut missing_buffer = mesh_core_render::PixelBuffer::new(24, 24);
    paint_settled(&missing_node, &mut missing_buffer);
    assert!(missing_buffer.data().chunks_exact(4).any(|px| px[3] > 0));

    let component = test_frontend_component(
        r#"
<template><box /></template>
<script lang="luau"></script>
"#,
    );
    assert!(
        component
            .record_missing_icon_diagnostic("missing-proof", vec!["material:no-such-icon".into()])
    );
    assert!(
        !component
            .record_missing_icon_diagnostic("missing-proof", vec!["material:no-such-icon".into()])
    );
    let diagnostics = component.diagnostics.as_ref().unwrap();
    assert_eq!(diagnostics.error_count(), 0);
    assert!(matches!(
        diagnostics.health(),
        mesh_core_diagnostics::HealthStatus::Degraded(message)
            if message.contains("missing-proof")
    ));
}

fn two_by_two_bmp() -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"BM");
    bytes.extend_from_slice(&70u32.to_le_bytes());
    bytes.extend_from_slice(&[0, 0, 0, 0]);
    bytes.extend_from_slice(&54u32.to_le_bytes());
    bytes.extend_from_slice(&40u32.to_le_bytes());
    bytes.extend_from_slice(&2i32.to_le_bytes());
    bytes.extend_from_slice(&(-2i32).to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&32u16.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&[0; 16]);
    bytes.extend_from_slice(&[0, 0, 255, 255]);
    bytes.extend_from_slice(&[0, 255, 0, 255]);
    bytes.extend_from_slice(&[255, 0, 0, 255]);
    bytes.extend_from_slice(&[0, 255, 255, 255]);
    bytes
}

#[test]
fn failed_component_card_is_styled_wrapped_and_bounded() {
    let mut component = test_frontend_component(
        r#"
<template><text>unavailable</text></template>
<script lang="luau">
function init()
    error("the weather provider returned a forecast without any hourly entries, so the widget could not build its chart for today")
end
</script>
"#,
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(900, 300);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(900, 300), &mut buffer, 1.0)
        .unwrap();

    let tree = component.last_tree.as_ref().expect("placeholder tree");
    let card = first_node_by_class(tree, "mesh-error-placeholder").expect("error card");
    assert!(card.layout.width > 0.0 && card.layout.width <= 420.0, "{:?}", card.layout);
    assert!(card.layout.height <= 132.0, "{:?}", card.layout);
    assert!(card.computed_style.background_color.a > 0);
    assert!(card.computed_style.border_width.top > 0.0);

    let cause = first_node_by_class(tree, "mesh-error-placeholder-cause").expect("cause");
    assert!(
        cause.layout.height > 16.5 && cause.layout.height <= 49.5,
        "the cause wraps to at most three lines: {:?}",
        cause.layout
    );
    for class in ["mesh-error-placeholder-title", "mesh-error-placeholder-hint"] {
        let line = first_node_by_class(tree, class).expect(class);
        assert!(line.layout.height < 24.0, "{class} is one line: {:?}", line.layout);
        assert!(
            line.layout.y + line.layout.height <= card.layout.y + card.layout.height,
            "{class} sits inside the card: {:?} in {:?}",
            line.layout,
            card.layout
        );
    }
    let text = rendered_text(&component);
    assert!(text.iter().any(|line| line.ends_with("ran into a problem")), "{text:?}");
    assert!(
        text.iter().all(|line| !line.contains("frontend runtime")),
        "{text:?}"
    );
}

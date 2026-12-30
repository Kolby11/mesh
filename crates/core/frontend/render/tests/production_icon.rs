use mesh_core_elements::Prop;
use mesh_core_elements::style::Color;
use mesh_core_elements::{LayoutRect, WidgetNode};
use mesh_core_icon::{
    FontAsset, FrontendIconBindings, IconMapping, IconPackBindings, ResolvedTarget, SupportedAxes,
};
use mesh_core_render::{PixelBuffer, paint_frontend_tree_at_for_module};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

fn test_guard() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|error| error.into_inner())
}

fn material_bindings() -> IconPackBindings {
    let module_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../modules/icon-packs/material-symbols");
    let font_path = module_dir.join("assets/MaterialSymbolsRounded.ttf");
    let font_bytes = mesh_core_resources::SharedBytes::from(std::fs::read(&font_path).unwrap());
    let glyphs = HashMap::from([("volume_up".to_string(), 0xe050)]);

    IconPackBindings {
        pack_id: "material-rounded".into(),
        module_id: "@mesh/icons-material-symbols".into(),
        mappings: HashMap::from([(
            "audio-volume-high".into(),
            IconMapping {
                target: "ms/volume_up".into(),
                multicolor: false,
            },
        )]),
        vocabularies: HashMap::new(),
        axes: SupportedAxes {
            fill: true,
            weight: true,
            grade: true,
            optical_size: true,
        },
        font_aliases: HashMap::from([(
            "ms".into(),
            FontAsset {
                family: "Material Symbols Rounded".into(),
                glyph_map_path: None,
                resolved_font_path: Some(font_path.clone()),
                prepared_font: Some(font_bytes),
                font_fingerprint: mesh_core_resources::resource_fingerprint(&font_path),
                prepared_glyphs: Some(Arc::new(glyphs)),
            },
        )]),
    }
}

#[test]
fn production_module_icon_path_renders_prepared_material_glyph() {
    let _guard = test_guard();
    let mut pack = material_bindings();
    pack.mappings.insert(
        "prepared-glyph.svg".into(),
        IconMapping {
            target: "ms/volume_up".into(),
            multicolor: false,
        },
    );
    mesh_core_icon::replace_default_bindings(
        vec![pack],
        vec![(
            "@mesh/navigation-bar".into(),
            FrontendIconBindings {
                declared_pack_chain: vec!["@mesh/icons-material-symbols".into()],
                ..FrontendIconBindings::default()
            },
        )],
        None,
    )
    .unwrap();

    let prepared = std::thread::spawn(|| {
        mesh_core_icon::ModuleIconLookup::new("@mesh/navigation-bar")
            .resolve_on_worker("prepared-glyph.svg", 18)
    })
    .join()
    .unwrap();
    assert!(matches!(
        prepared,
        mesh_core_icon::IconResolution::Found {
            target: ResolvedTarget::Glyph { .. },
            ..
        }
    ));
    assert_eq!(
        mesh_core_icon::prepared_icon_for_module("@mesh/navigation-bar", "prepared-glyph.svg", 18),
        Some(prepared),
        "large shared fonts must not make a resolved name repeat asynchronous lookups"
    );
    let resolution =
        mesh_core_icon::resolve_icon_for_module("@mesh/navigation-bar", "audio-volume-high", 18);
    assert!(matches!(
        resolution,
        mesh_core_icon::IconResolution::Found {
            target: ResolvedTarget::Glyph { .. },
            ..
        }
    ));

    let mut root = WidgetNode::new("box");
    root.set_module_id("@mesh/desk");
    root.layout = LayoutRect {
        x: 0.0,
        y: 0.0,
        width: 32.0,
        height: 32.0,
    };
    root.computed_style.background_color = Color::TRANSPARENT;

    let mut icon = WidgetNode::new("icon");
    icon.set_module_id("@mesh/navigation-bar");
    icon.layout = LayoutRect {
        x: 4.0,
        y: 4.0,
        width: 24.0,
        height: 24.0,
    };
    icon.computed_style.background_color = Color::TRANSPARENT;
    icon.computed_style.color = Color::WHITE;
    icon.computed_style.icon_fill = Some(0.0);
    icon.computed_style.icon_weight = Some(400.0);
    icon.attributes
        .insert(Prop::Name, "audio-volume-high".into());
    icon.attributes.insert(Prop::Size, "18".into());
    root.children.push(icon);

    let mut buffer = PixelBuffer::new(32, 32);
    paint_frontend_tree_at_for_module(&root, &mut buffer, 1.0, 0.0, 0.0, None, Some("@mesh/desk"));

    let opaque = buffer
        .data()
        .chunks_exact(4)
        .filter(|pixel| pixel[3] != 0)
        .count();
    assert!(
        opaque > 8,
        "prepared font glyph should paint more than a marker: {opaque}"
    );

    let mut missing_root = root.clone();
    missing_root.children[0]
        .attributes
        .insert(Prop::Name, "definitely-missing-icon".into());
    let mut missing_buffer = PixelBuffer::new(32, 32);
    paint_frontend_tree_at_for_module(
        &missing_root,
        &mut missing_buffer,
        1.0,
        0.0,
        0.0,
        None,
        Some("@mesh/desk"),
    );
    assert_ne!(
        buffer.data(),
        missing_buffer.data(),
        "a resolved Material glyph must not paint the same crossed-box fallback as a missing icon"
    );
}

fn paint_missing_icon(consumer: &mesh_core_render::ResourcePaintConsumer) {
    let mut icon = WidgetNode::new("icon");
    icon.set_module_id("@mesh/never-bound");
    icon.layout = LayoutRect {
        x: 0.0,
        y: 0.0,
        width: 16.0,
        height: 16.0,
    };
    icon.computed_style.background_color = Color::TRANSPARENT;
    icon.attributes
        .insert(Prop::Name, "missing-repaint-loop-icon".into());
    icon.attributes.insert(Prop::Size, "16".into());
    let _scope = consumer.enter();
    let mut buffer = PixelBuffer::new(16, 16);
    paint_frontend_tree_at_for_module(&icon, &mut buffer, 1.0, 0.0, 0.0, None, None);
}

fn settle_icon_resolution_jobs() {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while mesh_core_render::icon_resolution_jobs_pending() {
        mesh_core_render::poll_icon_resolution_jobs();
        assert!(
            std::time::Instant::now() < deadline,
            "icon resolution job never settled"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// A missing icon must settle: its resolution job finding nothing changes no
/// pixels, so it neither wakes the consumer nor is resubmitted by the repaint.
#[test]
fn missing_icon_resolution_does_not_request_repaints() {
    let _guard = test_guard();
    mesh_core_icon::replace_default_registry(Arc::new(std::sync::Mutex::new(
        mesh_core_icon::IconRegistry::empty(),
    )));
    let consumer = mesh_core_render::ResourcePaintConsumer::default();
    for _ in 0..3 {
        paint_missing_icon(&consumer);
        settle_icon_resolution_jobs();
        assert!(
            !consumer.take_ready(),
            "a missing icon's resolution job requested a repaint"
        );
    }
}

fn named_icon(name: &str) -> WidgetNode {
    let mut node = WidgetNode::new("icon");
    node.set_module_id("@mesh/async-icon-test");
    node.layout = LayoutRect {
        x: 0.0,
        y: 0.0,
        width: 16.0,
        height: 16.0,
    };
    node.computed_style.background_color = Color::TRANSPARENT;
    node.computed_style.color = Color::WHITE;
    node.attributes.insert(Prop::Name, name.into());
    node.attributes.insert(Prop::Size, "16".into());
    node
}

fn paint_icon(
    node: &WidgetNode,
    consumer: &mesh_core_render::ResourcePaintConsumer,
) -> PixelBuffer {
    let _scope = consumer.enter();
    let mut buffer = PixelBuffer::new(16, 16);
    paint_frontend_tree_at_for_module(node, &mut buffer, 1.0, 0.0, 0.0, None, None);
    buffer
}

fn wait_for_icon(consumer: &mesh_core_render::ResourcePaintConsumer) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !consumer.is_ready() {
        mesh_core_render::poll_icon_resolution_jobs();
        mesh_core_render::poll_icon_raster_jobs();
        assert!(
            std::time::Instant::now() < deadline,
            "icon completion never woke its consumer"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

fn install_theme(root: &std::path::Path, name: &str, color: &str) {
    let theme = root.join("AsyncIconTest");
    std::fs::create_dir_all(theme.join("scalable")).unwrap();
    std::fs::write(theme.join("index.theme"), "[Icon Theme]\nName=AsyncIconTest\nDirectories=scalable\n\n[scalable]\nSize=16\nType=Scalable\nMinSize=1\nMaxSize=512\n").unwrap();
    std::fs::write(theme.join("scalable").join(format!("{name}.svg")), format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="{color}"/></svg>"#)).unwrap();
    let mut registry = mesh_core_icon::IconRegistry::from_catalog(Arc::new(
        mesh_core_resources::SystemResourceCatalog::from_icon_dirs(vec![root.into()]),
    ))
    .unwrap();
    registry.set_shell_default_pack(Some("AsyncIconTest".into()));
    mesh_core_icon::replace_default_registry(Arc::new(std::sync::Mutex::new(registry)));
}

fn has_colour(buffer: &PixelBuffer, expected: [u8; 4]) -> bool {
    buffer.data().chunks_exact(4).all(|pixel| pixel == expected)
}

#[test]
fn cold_icon_lookup_repaints_only_consumers_and_rejects_old_catalogs() {
    let _guard = test_guard();
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let consumer = mesh_core_render::ResourcePaintConsumer::default();
    let other = mesh_core_render::ResourcePaintConsumer::default();
    let unrelated = mesh_core_render::ResourcePaintConsumer::default();
    let icon = named_icon("cold-test");
    let mut previous = [0; 4];
    for (root, color, expected) in [
        (first.path(), "#ff0000", [0, 0, 255, 255]),
        (second.path(), "#0000ff", [255, 0, 0, 255]),
    ] {
        install_theme(root, "cold-test", color);
        consumer.take_ready();
        other.take_ready();
        let initial = paint_icon(&icon, &consumer);
        assert!(
            has_colour(&initial, previous),
            "pending lookup must keep the last colour or stay transparent on a cold start"
        );
        let other_initial = paint_icon(&icon, &other);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            wait_for_icon(&consumer);
            consumer.take_ready();
            let pixels = paint_icon(&icon, &consumer);
            if has_colour(&pixels, expected) {
                break;
            }
            assert!(has_colour(&pixels, previous));
            assert!(std::time::Instant::now() < deadline);
        }
        assert!(has_colour(&other_initial, expected) || other.is_ready());
        assert!(!unrelated.is_ready());
        previous = expected;
    }
}

/// Host icon directories are not watched and installing an icon advances no
/// resource revision, so the miss itself has to be looked up again.
#[test]
fn an_icon_installed_after_it_painted_missing_repaints_those_who_painted_it() {
    let _guard = test_guard();
    let root = tempfile::tempdir().unwrap();
    install_theme(root.path(), "present", "#ff0000");
    let first = mesh_core_render::ResourcePaintConsumer::default();
    let second = mesh_core_render::ResourcePaintConsumer::default();
    let idle = mesh_core_render::ResourcePaintConsumer::default();
    let unrelated = mesh_core_render::ResourcePaintConsumer::default();
    let installed_later = named_icon("installed-later");
    let never_installed = named_icon("never-installed");

    for (icon, consumer) in [(&installed_later, &first), (&never_installed, &idle)] {
        paint_icon(icon, consumer);
        wait_for_icon(consumer);
        consumer.take_ready();
        paint_icon(icon, consumer);
    }
    let marker = paint_icon(&installed_later, &second);
    assert!(marker.data().chunks_exact(4).any(|pixel| pixel[3] != 0));
    settle_icon_resolution_jobs();
    assert!(!first.is_ready() && !second.is_ready() && !idle.is_ready());

    std::fs::write(
        root.path().join("AsyncIconTest/scalable/installed-later.svg"),
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="#0000ff"/></svg>"##,
    )
    .unwrap();
    std::thread::sleep(
        mesh_core_icon::NEGATIVE_LOOKUP_LIFETIME + std::time::Duration::from_millis(300),
    );

    paint_icon(&never_installed, &idle);
    settle_icon_resolution_jobs();
    assert!(
        !idle.is_ready(),
        "looking a missing icon up again and finding nothing repaints nobody"
    );

    let still_marker = paint_icon(&installed_later, &first);
    assert_eq!(still_marker.data(), marker.data());
    wait_for_icon(&first);
    assert!(second.is_ready(), "every consumer that painted the marker repaints");
    assert!(!unrelated.is_ready() && !idle.is_ready());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        first.take_ready();
        if has_colour(&paint_icon(&installed_later, &first), [255, 0, 0, 255]) {
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        wait_for_icon(&first);
    }
}

#[test]
fn painting_does_not_wait_for_the_committed_registry_lock() {
    let _guard = test_guard();
    let registry = Arc::new(std::sync::Mutex::new(mesh_core_icon::IconRegistry::empty()));
    mesh_core_icon::replace_default_registry(Arc::clone(&registry));
    let (locked_send, locked_recv) = std::sync::mpsc::channel();
    let (release_send, release_recv) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || {
        let _locked = registry.lock().unwrap();
        locked_send.send(()).unwrap();
        release_recv
            .recv_timeout(std::time::Duration::from_secs(2))
            .is_ok()
    });
    locked_recv.recv().unwrap();
    let consumer = mesh_core_render::ResourcePaintConsumer::default();
    let icon = named_icon("unknown-while-locked");
    let initial = paint_icon(&icon, &consumer);
    let other = mesh_core_render::ResourcePaintConsumer::default();
    let other_initial = paint_icon(&icon, &other);
    release_send.send(()).ok();
    assert!(
        holder.join().unwrap(),
        "painting waited for a blocking registry lock"
    );
    assert!(initial.data().iter().all(|byte| *byte == 0));
    assert!(other_initial.data().iter().all(|byte| *byte == 0));
    wait_for_icon(&consumer);
    assert!(
        other.is_ready(),
        "all consumers of a pending lookup must be notified"
    );
    consumer.take_ready();
    let missing = paint_icon(&icon, &consumer);
    assert!(missing.data().chunks_exact(4).any(|pixel| pixel[3] != 0));
    settle_icon_resolution_jobs();
    let _ = paint_icon(&icon, &consumer);
    settle_icon_resolution_jobs();
    assert!(
        !consumer.take_ready(),
        "terminal missing icons must settle after one repaint"
    );
}

#[test]
fn a_known_missing_icon_keeps_its_marker_while_the_registry_is_busy() {
    let _guard = test_guard();
    let registry = Arc::new(std::sync::Mutex::new(mesh_core_icon::IconRegistry::empty()));
    mesh_core_icon::replace_default_registry(Arc::clone(&registry));
    let consumer = mesh_core_render::ResourcePaintConsumer::default();
    let icon = named_icon("missing-before-contention");
    let marker = paint_icon(&icon, &consumer);
    assert!(marker.data().chunks_exact(4).any(|pixel| pixel[3] != 0));

    let locked = registry.lock().unwrap();
    let busy = paint_icon(&icon, &consumer);
    drop(locked);
    settle_icon_resolution_jobs();
    assert!(busy.data() == marker.data(), "the marker blanked for a frame");
}

#[test]
fn relative_file_names_resolve_on_the_worker_without_false_missing_markers() {
    let _guard = test_guard();
    struct RestoreDirectory(PathBuf);
    impl Drop for RestoreDirectory {
        fn drop(&mut self) {
            std::env::set_current_dir(&self.0).unwrap();
        }
    }
    let _restore = RestoreDirectory(std::env::current_dir().unwrap());
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(temp.path().join("local.svg"), r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="white"/></svg>"#).unwrap();
    std::env::set_current_dir(temp.path()).unwrap();
    mesh_core_icon::replace_default_registry(Arc::new(std::sync::Mutex::new(
        mesh_core_icon::IconRegistry::empty(),
    )));
    let consumer = mesh_core_render::ResourcePaintConsumer::default();
    let icon = named_icon("local.svg");
    assert!(
        paint_icon(&icon, &consumer)
            .data()
            .iter()
            .all(|byte| *byte == 0)
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        wait_for_icon(&consumer);
        consumer.take_ready();
        let pixels = paint_icon(&icon, &consumer);
        if pixels.data().chunks_exact(4).all(|pixel| pixel[3] == 255) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "relative file icon did not become ready"
        );
    }
}

#[test]
fn named_and_source_icons_preserve_colour_while_symbolic_files_inherit_tint() {
    let _guard = test_guard();
    let root = tempfile::tempdir().unwrap();
    install_theme(root.path(), "colour-policy-test", "#ff0000");
    let regular = root
        .path()
        .join("AsyncIconTest/scalable/colour-policy-test.svg");
    let symbolic = root
        .path()
        .join("AsyncIconTest/scalable/colour-policy-test-symbolic.svg");
    std::fs::copy(&regular, &symbolic).unwrap();
    for (source, name, expected) in [
        // A named lookup prefers the theme's `-symbolic` variant (05 §6).
        (false, "colour-policy-test", [0, 255, 0, 255]),
        (false, "colour-policy-test-symbolic", [0, 255, 0, 255]),
        (true, regular.to_str().unwrap(), [0, 0, 255, 255]),
        (true, symbolic.to_str().unwrap(), [0, 255, 0, 255]),
    ] {
        let mut icon = named_icon(name);
        icon.computed_style.color = Color {
            r: 0,
            g: 255,
            b: 0,
            a: 255,
        };
        if source {
            icon.attributes.remove(Prop::Name);
            icon.attributes.insert(Prop::Src, name.into());
        }
        let consumer = mesh_core_render::ResourcePaintConsumer::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            mesh_core_render::poll_icon_resolution_jobs();
            mesh_core_render::poll_icon_raster_jobs();
            let pixels = paint_icon(&icon, &consumer);
            if pixels.data().chunks_exact(4).any(|pixel| pixel[3] != 0) {
                assert!(
                    has_colour(&pixels, expected),
                    "source={source}, name={name}"
                );
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "icon never became ready"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}

#[test]
fn linked_svg_reuses_ready_pixels_until_the_image_changes() {
    let _guard = test_guard();
    let dir = tempfile::tempdir().unwrap();
    let linked = dir.path().join("art&work.png");
    let svg = dir.path().join("tile.svg");
    let write_image = |rgb| {
        let next = dir.path().join("next.png");
        image::RgbaImage::from_pixel(16, 16, image::Rgba(rgb))
            .save(&next)
            .unwrap();
        std::fs::rename(next, &linked).unwrap();
    };
    write_image([255, 0, 0, 255]);
    std::fs::write(&svg, r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><image href="art&amp;work.png" width="16" height="16"/></svg>"#).unwrap();
    let mut icon = named_icon("");
    icon.attributes.remove(Prop::Name);
    icon.attributes
        .insert(Prop::Src, svg.to_str().unwrap().into());
    let consumer = mesh_core_render::ResourcePaintConsumer::default();
    let settle = |expected| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            mesh_core_render::poll_icon_raster_jobs();
            mesh_core_render::poll_icon_resolution_jobs();
            if has_colour(&paint_icon(&icon, &consumer), expected) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "linked pixels did not update"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    };
    settle([0, 0, 255, 255]);
    mesh_core_render::poll_icon_raster_jobs();
    let mut submitted = 0;
    for _ in 0..32 {
        consumer.take_ready();
        assert!(has_colour(&paint_icon(&icon, &consumer), [0, 0, 255, 255]));
        if mesh_core_render::icon_raster_jobs_pending() {
            submitted += 1;
            wait_for_icon(&consumer);
            mesh_core_render::poll_icon_raster_jobs();
        }
    }
    assert_eq!(
        submitted, 0,
        "unchanged independent paints queued raster work"
    );
    write_image([0, 0, 255, 128]);
    settle([128, 0, 0, 128]);
}

#[test]
fn large_background_image_stays_visible_on_independent_paints() {
    let _guard = test_guard();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("large.png");
    image::RgbaImage::from_pixel(4096, 3584, image::Rgba([255, 0, 0, 255]))
        .save(&path)
        .unwrap();
    let mut node = WidgetNode::new("box");
    node.id = 1;
    node.layout = LayoutRect {
        x: 0.0,
        y: 0.0,
        width: 16.0,
        height: 16.0,
    };
    node.computed_style.background_paint = mesh_core_elements::style::BackgroundPaint::Image(
        mesh_core_elements::style::StyleImageSource {
            path: path.to_str().unwrap().into(),
        },
    );
    let consumer = mesh_core_render::ResourcePaintConsumer::default();
    let paint = || paint_icon(&node, &consumer);
    let settle = |expected| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            mesh_core_render::poll_image_decode_jobs();
            if has_colour(&paint(), expected) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "background image failed to settle"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    };
    settle([0, 0, 255, 255]);
    let started = std::time::Instant::now();
    let mut misses = 0;
    for _ in 0..6 {
        if !has_colour(&paint(), [0, 0, 255, 255]) {
            misses += 1;
            settle([0, 0, 255, 255]);
        }
    }
    eprintln!(
        "six warm background paints: {misses} missing frames, {:?}",
        started.elapsed()
    );
    assert_eq!(misses, 0);
    let next = dir.path().join("next.png");
    image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 255, 255]))
        .save(&next)
        .unwrap();
    std::fs::rename(next, path).unwrap();
    settle([255, 0, 0, 255]);
}

/// A file whose raster fails settles on the missing-icon marker: one job, one
/// repaint, and nothing queued by the paints after it.
#[test]
fn a_corrupt_icon_file_paints_the_missing_marker_and_stops_queuing_jobs() {
    let _guard = test_guard();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("corrupt.svg");
    std::fs::write(&path, "<svg this is not xml").unwrap();
    let mut icon = named_icon("unused");
    icon.attributes.remove(Prop::Name);
    icon.attributes
        .insert(Prop::Src, path.to_str().unwrap().into());
    let consumer = mesh_core_render::ResourcePaintConsumer::default();

    paint_icon(&icon, &consumer);
    wait_for_icon(&consumer);
    assert!(consumer.take_ready());

    for _ in 0..32 {
        let painted = paint_icon(&icon, &consumer);
        assert!(
            painted.data().chunks_exact(4).any(|pixel| pixel[3] != 0),
            "the missing-icon marker is drawn"
        );
        mesh_core_render::poll_icon_raster_jobs();
        assert!(!mesh_core_render::icon_raster_jobs_pending());
        assert!(!consumer.take_ready());
    }
}

#[test]
fn two_consumers_with_different_background_images_both_settle() {
    let _guard = test_guard();
    let dir = tempfile::tempdir().unwrap();
    let image_box = |name: &str, colour: [u8; 4]| {
        let path = dir.path().join(name);
        image::RgbaImage::from_pixel(3000, 2000, image::Rgba(colour))
            .save(&path)
            .unwrap();
        let mut node = WidgetNode::new("box");
        node.id = 1;
        node.layout = LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 16.0,
            height: 16.0,
        };
        node.computed_style.background_paint = mesh_core_elements::style::BackgroundPaint::Image(
            mesh_core_elements::style::StyleImageSource {
                path: path.to_str().unwrap().into(),
            },
        );
        node
    };
    let boxes = [
        (image_box("red.png", [255, 0, 0, 255]), [0, 0, 255, 255]),
        (image_box("blue.png", [0, 0, 255, 255]), [255, 0, 0, 255]),
    ];
    let consumers = [
        mesh_core_render::ResourcePaintConsumer::default(),
        mesh_core_render::ResourcePaintConsumer::default(),
    ];
    let mut settled = [false; 2];
    for ((node, _), consumer) in boxes.iter().zip(&consumers) {
        paint_icon(node, consumer);
    }
    // Repaint only on request, as the shell does.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while settled != [true; 2] {
        mesh_core_render::poll_image_decode_jobs();
        for (index, (node, expected)) in boxes.iter().enumerate() {
            if consumers[index].take_ready() {
                settled[index] = has_colour(&paint_icon(node, &consumers[index]), *expected);
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "an image never settled: {settled:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

use super::*;

// MESH_THEME_PREVIEW_DIR=/tmp/x cargo test -p mesh-core-frontend-runtime --lib theme_preview -- --ignored --nocapture

const BAR: (u32, u32) = (1600, 46);
const BAR_PADDED: (u32, u32) = (1600, 246);

fn themes() -> Vec<(&'static str, Theme, &'static str)> {
    vec![
        ("tapedeck", themed("tapedeck", "Tapedeck"), "tapedeck"),
        ("glass", themed("liquid-glass", "Liquid Glass"), "islands"),
    ]
}

fn out_dir() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("MESH_THEME_PREVIEW_DIR")?);
    std::fs::create_dir_all(&dir).unwrap();
    Some(dir)
}

/// Writes premultiplied BGRA pixels composited over a mid-grey backdrop as a
/// binary PPM so the preview shows translucent chrome.
fn write_ppm(dir: &std::path::Path, label: &str, pixels: &PixelBuffer) {
    let (w, h) = (pixels.width(), pixels.height());
    let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
    for chunk in pixels.data().chunks_exact(4) {
        let a = chunk[3] as f32 / 255.0;
        let bg = [0x3a as f32, 0x6e as f32, 0x8f as f32];
        let (b, g, r) = (chunk[0] as f32, chunk[1] as f32, chunk[2] as f32);
        out.push((r + bg[0] * (1.0 - a)).min(255.0) as u8);
        out.push((g + bg[1] * (1.0 - a)).min(255.0) as u8);
        out.push((b + bg[2] * (1.0 - a)).min(255.0) as u8);
    }
    std::fs::write(dir.join(format!("{label}.ppm")), out).unwrap();
}

fn render(
    component: &mut FrontendSurfaceComponent,
    theme: &Theme,
    extent: SurfaceExtent,
) -> PixelBuffer {
    let mut pixels = PixelBuffer::new(extent.padded.0, extent.padded.1);
    for _ in 0..3 {
        component.request_paint();
        component.paint_raster(theme, extent, &mut pixels, 1.0).unwrap();
        mesh_core_scripting::clock::sleep(Duration::from_millis(250));
        let _ = component.tick();
    }
    component.request_paint();
    component.paint_raster(theme, extent, &mut pixels, 1.0).unwrap();
    pixels
}

fn popups(
    dir: &std::path::Path,
    label: &str,
    component: &mut FrontendSurfaceComponent,
) {
    for request in component.child_surface_requests() {
        let (w, h) = request.content_size;
        let (l, t, r, b) = request.content_padding;
        let mut pixels = PixelBuffer::new(w + l + r, h + t + b);
        component
            .paint_child_surface_raster(&request.node_key, &mut pixels, 1.0, (l, t), false)
            .unwrap();
        let key = request.node_key.replace(['/', ':'], "_");
        write_ppm(dir, &format!("{label}-popup{key}"), &pixels);
    }
}

fn set_layout(component: &mut FrontendSurfaceComponent, module: &str, layout: &str) {
    let mut settings = component.settings.clone();
    Arc::make_mut(&mut settings).set_namespace(
        module,
        serde_json::json!({"props":{"global":{"desktop_layout": layout}}}),
    );
    component.apply_settings(&settings).unwrap();
}

fn hover_tooltip(component: &mut FrontendSurfaceComponent, theme: &Theme, key: &str, size: (u32, u32)) {
    let (l, t, r, b) =
        find_node_bounds_by_key(component.last_tree.as_ref().unwrap(), key, 0.0, 0.0).unwrap();
    component
        .handle_input(
            theme,
            size.0,
            size.1,
            ComponentInput::PointerMove {
                x: (l + r) / 2.0,
                y: (t + b) / 2.0,
            },
        )
        .unwrap();
    component.tooltip_visible = true;
    component.tooltip_appeared_at = Some(std::time::Instant::now() - Duration::from_secs(2));
}

#[test]
#[ignore = "writes theme previews to MESH_THEME_PREVIEW_DIR"]
fn theme_preview_bar() {
    let Some(dir) = out_dir() else { return };
    let catalog = GlassCatalog::new();
    for (label, theme, layout) in themes() {
        let mut bar = catalog.mount("glass-bar");
        set_layout(&mut bar, "@mesh/glass-bar", layout);
        update(&mut bar, "mesh.apps", glass_apps_payload(3, 6));
        let extent = SurfaceExtent::padded(BAR, BAR_PADDED);
        render(&mut bar, &theme, extent);
        let key = reference(&bar, "glassLauncher");
        hover_tooltip(&mut bar, &theme, &key, BAR_PADDED);
        let pixels = render(&mut bar, &theme, extent);
        write_ppm(&dir, &format!("{label}-bar-tooltip"), &pixels);
        popups(&dir, &format!("{label}-bar-tooltip"), &mut bar);

        bar.tooltip_visible = false;
        bar.key_hints.sticky = true;
        bar.key_hints.repaint = true;
        let pixels = render(&mut bar, &theme, extent);
        write_ppm(&dir, &format!("{label}-bar-keyhints"), &pixels);
        bar.key_hints.sticky = false;
        bar.key_hints.repaint = true;

        let mut bar = catalog.mount("glass-bar");
        set_layout(&mut bar, "@mesh/glass-bar", layout);
        update(
            &mut bar,
            "mesh.notifications",
            serde_json::json!({"available": true, "dnd": false, "dnd_until": 0, "notifications": [
                {"id": 7, "app_name": "Mail", "summary": "Lunch?", "body": "Noon at the usual place",
                 "actions": [{"key": "reply", "label": "Reply"}]}
            ]}),
        );
        render(&mut bar, &theme, extent);
        press(&mut bar, "glassCalendar", BAR.0, BAR.1);
        render(&mut bar, &theme, extent);
        popups(&dir, &format!("{label}-date"), &mut bar);
    }
}

#[test]
#[ignore = "writes theme previews to MESH_THEME_PREVIEW_DIR"]
fn theme_preview_dock() {
    let Some(dir) = out_dir() else { return };
    let catalog = GlassCatalog::new();
    let layouts = [("tapedeck", "tapedeck"), ("glass", "shelf")];
    for ((label, theme, _), (_, layout)) in themes().into_iter().zip(layouts) {
        let mut dock = catalog.mount("glass-dock");
        set_layout(&mut dock, "@mesh/glass-dock", layout);
        update(&mut dock, "mesh.apps", glass_apps_payload(6, 12));
        let size = (1200, 180);
        let extent = SurfaceExtent::unpadded(size.0, size.1);
        render(&mut dock, &theme, extent);
        let key = reference(&dock, "app-2");
        hover_tooltip(&mut dock, &theme, &key, size);
        let pixels = render(&mut dock, &theme, extent);
        write_ppm(&dir, &format!("{label}-dock-tooltip"), &pixels);
        popups(&dir, &format!("{label}-dock-tooltip"), &mut dock);
        dock.tooltip_visible = false;
        dock.key_hints.sticky = true;
        dock.key_hints.repaint = true;
        let pixels = render(&mut dock, &theme, extent);
        write_ppm(&dir, &format!("{label}-dock-keyhints"), &pixels);
    }
}

#[test]
#[ignore = "writes theme previews to MESH_THEME_PREVIEW_DIR"]
fn theme_preview_widgets() {
    let Some(dir) = out_dir() else { return };
    let catalog = GlassCatalog::new();
    let layouts = [("tapedeck", "tapedeck"), ("glass", "widgets")];
    for ((label, theme, _), (_, layout)) in themes().into_iter().zip(layouts) {
        let mut widgets = catalog.mount("glass-widgets");
        set_layout(&mut widgets, "@mesh/glass-widgets", layout);
        update(
            &mut widgets,
            "mesh.media",
            serde_json::json!({"available": true, "players": [{"id": "p", "name": "Player",
                "title": "Song title", "artist": "Artist", "album": "Album", "status": "Playing",
                "position": 30000000, "length": 180000000, "can_seek": true}], "active": "p"}),
        );
        let size = (1600, 260);
        let pixels = render(&mut widgets, &theme, SurfaceExtent::unpadded(size.0, size.1));
        write_ppm(&dir, &format!("{label}-widgets"), &pixels);
        popups(&dir, &format!("{label}-widgets"), &mut widgets);
    }
}

#[test]
#[ignore = "writes theme previews to MESH_THEME_PREVIEW_DIR"]
fn theme_preview_osd() {
    let Some(dir) = out_dir() else { return };
    let catalog = GlassCatalog::new();
    for (label, theme, _) in themes() {
        let mut osd = catalog.mount("level-osd");
        let size = (600, 200);
        let pixels = render(&mut osd, &theme, SurfaceExtent::unpadded(size.0, size.1));
        write_ppm(&dir, &format!("{label}-osd"), &pixels);
    }
}

#[test]
fn desktop_shadows_paint_into_surface_padding() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let mut widgets = GlassCatalog::new().mount("glass-widgets");
    set_layout(&mut widgets, "@mesh/glass-widgets", "rail");
    let theme = themed("bubblegum", "Bubblegum");
    let extent = SurfaceExtent::padded((1600, 248), (1600, 254));
    let pixels = render(&mut widgets, &theme, extent);
    let tree = widgets.last_tree.as_ref().unwrap();
    let bounds = mesh_core_render::display_list::widget_subtree_visual_bounds(tree).unwrap();
    assert_eq!(bounds.y + bounds.height, 254.0);
    assert_eq!(widgets.last_surface_size, Some((1600, 248)));
    let alpha = |x: usize, y: usize| pixels.data()[4 * (1600 * y + x) + 3];
    assert_eq!(alpha(150, 253), 255);
    assert_eq!(alpha(0, 0), 0);
    assert!((380..440).any(|x| alpha(x, 100) == 0), "the gap between cards stays clear");
    assert_eq!(alpha(600, 220), 0);
}

#[test]
fn bubblegum_sidebar_lists_running_apps_between_workspaces_and_status() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let catalog = GlassCatalog::new();
    let theme = themed("bubblegum", "Bubblegum");
    for (height, count) in [(1768, 12), (640, 45)] {
        let mut bar = catalog.mount("glass-bar");
        set_layout(&mut bar, "@mesh/glass-bar", "rail");
        bar.surface_layout.edge = mesh_core_wayland::Edge::Left;
        update(&mut bar, "mesh.apps", glass_apps_payload(count, count));
        let pixels = render(&mut bar, &theme, SurfaceExtent::unpadded(74, height));
        if let Some(dir) = out_dir() {
            write_ppm(&dir, &format!("sidebar-{height}"), &pixels);
        }
        let tree = bar.last_tree.as_ref().unwrap();
        let rect = |class| first_node_by_class(tree, class).unwrap().layout;
        let glyph = first_node_by_class(tree, "trigger-glyph").unwrap();
        assert_eq!(glyph.computed_style.color.a, 255);
        for class in [
            "desktop-bar", "rail-menu", "switcher-slot", "trigger-glyph", "ws-rail",
            "rail-app", "status", "clock-rail",
        ] {
            let item = rect(class);
            assert!((item.x + item.width / 2.0 - 37.0).abs() <= 0.5, "{class} {item:?}");
        }
        let list = rect("rail-apps");
        assert!(list.y > rect("ws-rail").y);
        assert!(list.y + list.height <= rect("status").y);
        assert!(rect("clock-rail").y + rect("clock-rail").height <= height as f32);
        assert!(first_node_with_ref(tree, "app-1").is_none());
        let first = first_node_with_ref(tree, "app-0").unwrap();
        let last = first_node_with_ref(tree, &format!("app-{}", count - 3)).unwrap();
        assert_eq!(rect("rail-focused"), first.layout);
        assert!(last.layout.y > first.layout.y);
        assert_eq!(last.layout.y + last.layout.height > list.y + list.height, height == 640);
        bar.focused_key = Some(reference(&bar, "app-3"));
        let requests = bar
            .handle_input(
                &theme,
                74,
                height,
                ComponentInput::KeyPressed {
                    key: "Enter".into(),
                    modifiers: Default::default(),
                },
            )
            .unwrap();
        assert!(requests.iter().any(|request| matches!(
            request,
            CoreRequest::ServiceCall { interface, command, payload, .. }
                if interface == "mesh.apps" && command == "activate"
                    && payload.to_string().contains("app-3")
        )), "{requests:?}");
    }
}

use super::*;

// MESH_THEME_PREVIEW_DIR=/tmp/x cargo test -p mesh-core-frontend-runtime --lib theme_preview -- --ignored --nocapture

const BAR: (u32, u32) = (1600, 46);
const BAR_PADDED: (u32, u32) = (1600, 246);

fn themed(name: &str, title: &str) -> Theme {
    let pack = mesh_core_theme::load_theme_from_source(
        &ThemeSourceHandle::new(root().join("modules/themes").join(name), "theme.css").unwrap(),
        name,
        title,
    )
    .unwrap();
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
        let module_theme = serde_json::from_value(manifest["mesh"]["theme"].clone()).unwrap_or_default();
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
        std::thread::sleep(Duration::from_millis(250));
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

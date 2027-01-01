use super::*;
use crate::component::testing::glass::{GlassCatalog, root, update};
use mesh_core_theme::{ThemeModule, ThemeModuleLayer};
use std::collections::HashMap;

const MODULES: [&str; 7] = [
    "zenith-frame",
    "zenith-bar",
    "zenith-dashboard",
    "zenith-session",
    "glass-notifications",
    "zenith-osd",
    "app-launcher",
];
const RAIL: u32 = 52;
const EDGE: u32 = 10;
const RADIUS: u32 = 25;

/// The Zenith pack composed with every module theme layer the composition's
/// surfaces read, as the shell composes it for the profile.
fn zenith_theme(mode: &str) -> Theme {
    let pack = shipped_theme_file("zenith", &format!("{mode}.css"));
    let declared = |dir: std::path::PathBuf| -> (ThemeModule, bool) {
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("module.json")).unwrap())
                .unwrap();
        let module = json["mesh"]
            .get("theme")
            .map(|theme| serde_json::from_value(theme.clone()).unwrap())
            .unwrap_or_default();
        let family = json["mesh"]["uses"]["modules"]
            .get("@glass/material")
            .is_some();
        (module, family)
    };
    let (material, _) = declared(root().join("modules/libraries/glass-material"));
    let mut layers = vec![ThemeModuleLayer {
        module_id: "@glass/material".into(),
        module: material,
        families: Vec::new(),
    }];
    for module in MODULES {
        let mod_dir = root().join("modules/frontend").join(module);
        let mod_id = mesh_core_module::manifest::load_canonical_manifest(&mod_dir)
            .unwrap()
            .manifest
            .package
            .id;
        let (declaration, family) = declared(mod_dir);
        layers.push(ThemeModuleLayer {
            module_id: mod_id,
            module: declaration,
            families: if family {
                vec!["@glass/material".into()]
            } else {
                Vec::new()
            },
        });
    }
    Theme::compose_layers(
        &default_theme(),
        &pack,
        "@zenith/theme",
        mode,
        layers,
        &HashMap::new(),
    )
    .unwrap()
}

/// Binds the shipped Material Symbols pack for every module the renders show.
/// The icon registry is process-global, so only render runs install it.
fn install_material_icons() {
    let dir = root().join("modules/icon-packs/material-symbols");
    let manifest: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("module.json")).unwrap()).unwrap();
    let pack = &manifest["mesh"]["contributes"]["icons"][0];
    let codepoints: HashMap<String, String> =
        serde_json::from_str(&std::fs::read_to_string(dir.join("codepoints.json")).unwrap())
            .unwrap();
    let glyphs = codepoints
        .into_iter()
        .filter_map(|(name, glyph)| Some((name, u32::from(glyph.chars().next()?))))
        .collect::<HashMap<_, _>>();
    let font_path = dir.join("assets/MaterialSymbolsRounded.ttf");
    let bindings = mesh_core_icon::IconPackBindings {
        pack_id: pack["id"].as_str().unwrap().into(),
        module_id: "@mesh/icons-material-symbols".into(),
        mappings: pack["mappings"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(name, target)| {
                (
                    name.clone(),
                    mesh_core_icon::IconMapping {
                        target: target.as_str().unwrap().into(),
                        multicolor: false,
                    },
                )
            })
            .collect(),
        vocabularies: HashMap::new(),
        axes: mesh_core_icon::SupportedAxes {
            fill: true,
            weight: true,
            grade: true,
            optical_size: true,
        },
        font_aliases: HashMap::from([(
            "ms".into(),
            mesh_core_icon::FontAsset {
                family: "Material Symbols Rounded".into(),
                glyph_map_path: None,
                resolved_font_path: Some(font_path.clone()),
                prepared_font: Some(mesh_core_resources::SharedBytes::from(
                    std::fs::read(&font_path).unwrap(),
                )),
                font_fingerprint: mesh_core_resources::resource_fingerprint(&font_path),
                prepared_glyphs: Some(Arc::new(glyphs)),
            },
        )]),
    };
    let frontends = MODULES
        .iter()
        .chain(["profile-switcher", "profile-menu"].iter())
        .map(|module| {
            let mod_id = mesh_core_module::manifest::load_canonical_manifest(
                &root().join("modules/frontend").join(module),
            )
            .unwrap()
            .manifest
            .package
            .id;
            (
                mod_id,
                mesh_core_icon::FrontendIconBindings {
                    declared_pack_chain: vec!["@mesh/icons-material-symbols".into()],
                    ..Default::default()
                },
            )
        })
        .collect();
    mesh_core_icon::replace_default_bindings(
        vec![bindings],
        frontends,
        Some("@mesh/icons-material-symbols".into()),
    )
    .unwrap();
}

fn feed(surface: &mut FrontendSurfaceComponent) {
    use serde_json::json;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64();
    for (service, payload) in [
        (
            "mesh.wm",
            json!({"available":true,"active_workspace":2,
                "active_window":{"title":"Field notes — Editor","app_id":"editor"},
                "workspaces":[{"id":1,"name":"1","windows":2},{"id":2,"name":"2","windows":1},{"id":4,"name":"4","windows":3}]}),
        ),
        (
            "mesh.network",
            json!({"available":true,"connectivity":"full","kind":"wifi","wifi_enabled":true,"ssid":"Studio","signal":78,"interface_name":"wlan0","networks":[]}),
        ),
        (
            "mesh.power",
            json!({"available":true,"level":72,"charging":false}),
        ),
        (
            "mesh.system",
            json!({"available":true,"cpu":34,"memory_used":6442450944_u64,"memory_total":17179869184_u64,
                "disk_used":214748364800_u64,"disk_total":536870912000_u64,"uptime":19800,"temperature":48}),
        ),
        (
            "mesh.weather",
            json!({"available":true,"location":"Bratislava","temperature":19,"feels_like":18,"unit":"C","condition":"partly-cloudy","is_day":true}),
        ),
        (
            "mesh.media",
            json!({"available":true,"playback_state":"playing","player":"Music","title":"Night train","artist":"Studio session","album":"Platform four","art_path":"","position":92,"length":218,"updated_at":now}),
        ),
        (
            "mesh.notifications",
            json!({"available":true,"dnd":false,"dnd_until":0,"notifications":[{"id":1,"app_name":"Calendar","app_icon":"","image":"",
                "summary":"Design review","body":"In 10 minutes · Room 4","urgency":1,"actions":[],"time":now,"popup":true}]}),
        ),
        (
            "mesh.audio",
            json!({"available":true,"percent":64,"muted":false}),
        ),
        (
            "mesh.brightness",
            json!({"available":true,"level":55}),
        ),
    ] {
        update(surface, service, payload);
    }
}

fn mount(
    catalog: &GlassCatalog,
    module: &str,
    instance: &str,
    props: serde_json::Value,
) -> FrontendSurfaceComponent {
    let mut surface = catalog.mount_instance(module, instance);
    if !props.is_null() {
        let mut settings = surface.settings.clone();
        Arc::make_mut(&mut settings).set_namespace(
            &catalog.module_id_for_dir(module),
            serde_json::json!({"props":{"global":props}}),
        );
        surface.apply_settings(&settings).unwrap();
    }
    feed(&mut surface);
    surface
}

/// Paints until entrance transitions settle and checks that no script error
/// reached the tree.
fn render(surface: &mut FrontendSurfaceComponent, theme: &Theme, width: u32, height: u32) -> PixelBuffer {
    surface.surface_size_changed(width, height);
    let mut pixels = PixelBuffer::new(width, height);
    let deadline = mesh_core_scripting::clock::now() + Duration::from_secs(3);
    loop {
        surface
            .paint_raster(theme, SurfaceExtent::unpadded(width, height), &mut pixels, 1.0)
            .unwrap();
        if !surface.wants_render() || mesh_core_scripting::clock::now() > deadline {
            break;
        }
        mesh_core_scripting::clock::sleep(Duration::from_millis(16));
    }
    assert_no_error_placeholder(surface);
    pixels
}

fn alpha(pixels: &PixelBuffer, x: u32, y: u32) -> u8 {
    pixels.data()[((y * pixels.width() + x) * 4 + 3) as usize]
}

/// Bounding box of painted pixels, as the compositor would size a
/// content-measured surface.
fn painted_bounds(pixels: &PixelBuffer) -> Option<(u32, u32, u32, u32)> {
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for y in 0..pixels.height() {
        for x in 0..pixels.width() {
            if alpha(pixels, x, y) != 0 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
    }
    (x0 < x1).then_some((x0, y0, x1 - x0, y1 - y0))
}

/// Premultiplied source-over of a cropped surface onto the desktop.
fn composite(
    desktop: &mut [u8],
    width: u32,
    source: &PixelBuffer,
    crop: (u32, u32, u32, u32),
    at: (u32, u32),
) {
    let (cx, cy, cw, ch) = crop;
    for y in 0..ch {
        for x in 0..cw {
            let (dx, dy) = (at.0 + x, at.1 + y);
            if dx >= width || dy as usize * width as usize * 4 >= desktop.len() {
                continue;
            }
            let s = (((cy + y) * source.width() + cx + x) * 4) as usize;
            let d = ((dy * width + dx) * 4) as usize;
            let a = u32::from(source.data()[s + 3]);
            for channel in 0..4 {
                let src = u32::from(source.data()[s + channel]);
                let dst = u32::from(desktop[d + channel]);
                desktop[d + channel] = (src + dst * (255 - a) / 255).min(255) as u8;
            }
        }
    }
}

struct Desktop {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl Desktop {
    fn place(&mut self, surface: &PixelBuffer, at: (u32, u32)) {
        let crop = (0, 0, surface.width(), surface.height());
        composite(&mut self.pixels, self.width, surface, crop, at);
    }

    /// Places a content-sized drawer the way layer-shell does: centred on
    /// its free axis inside the area the frame and bar leave.
    fn place_drawer(&mut self, surface: &PixelBuffer, anchor: &str) -> (u32, u32, u32, u32) {
        let (x, y, w, h) = painted_bounds(surface).expect("drawer painted nothing");
        let inner_w = self.width - RAIL - EDGE;
        let inner_h = self.height - 2 * EDGE;
        let at = match anchor {
            "top" => (RAIL + (inner_w - w) / 2, EDGE),
            "right-top" => (self.width - EDGE - (x + w), EDGE),
            _ => (self.width - EDGE - (x + w), EDGE + (inner_h - h) / 2),
        };
        let crop = if anchor == "right-top" {
            (0, 0, x + w, y + h)
        } else {
            (x, y, w, h)
        };
        composite(&mut self.pixels, self.width, surface, crop, at);
        (at.0, at.1, crop.2, crop.3)
    }

    /// Writes the shell layer as straight-alpha BGRA when
    /// `MESH_ZENITH_RENDER_DIR` names a directory, for compositing over a
    /// wallpaper outside the test.
    fn save(&self, name: &str) {
        let Some(dir) = std::env::var_os("MESH_ZENITH_RENDER_DIR") else {
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut straight = self.pixels.clone();
        for pixel in straight.chunks_exact_mut(4) {
            let a = u32::from(pixel[3]);
            if a != 0 && a != 255 {
                for channel in &mut pixel[..3] {
                    *channel = (u32::from(*channel) * 255 / a).min(255) as u8;
                }
            }
        }
        std::fs::write(
            dir.join(format!("{name}-{}x{}.bgra", self.width, self.height)),
            straight,
        )
        .unwrap();
    }
}

#[test]
fn zenith_surfaces_mount_and_render_the_framed_desktop() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let catalog = GlassCatalog::with_extra_modules(&MODULES);
    if std::env::var_os("MESH_ZENITH_RENDER_DIR").is_some() {
        install_material_icons();
    }
    let resources = mesh_core_render::ResourcePaintConsumer::default();
    let _resource_scope = resources.enter();
    for mode in ["dark", "light"] {
        let theme = zenith_theme(mode);
        let surface_color = theme
            .resolve_token_references("var(--color-surface)")
            .unwrap();
        for (width, height) in [(1280_u32, 800_u32), (2880, 1620)] {
            let mut canvas = mount(&catalog, "zenith-frame", "@zenith/frame#default", serde_json::Value::Null);
            let mut bar = mount(&catalog, "zenith-bar", "@zenith/bar#default", serde_json::Value::Null);
            let mut dashboard = mount(&catalog, "zenith-dashboard", "@zenith/dashboard#default", serde_json::Value::Null);
            let mut session = mount(&catalog, "zenith-session", "@zenith/session#default", serde_json::Value::Null);
            let mut toasts = mount(
                &catalog,
                "glass-notifications",
                "@glass/notifications#default",
                serde_json::json!({"side_inset":"12px"}),
            );
            let mut osd = mount(&catalog, "zenith-osd", "@zenith/osd#default", serde_json::Value::Null);
            update(&mut osd, "mesh.audio", serde_json::json!({"available":true,"percent":72,"muted":false}));

            let frame = render(&mut canvas, &theme, width, height);
            let mut strips = Vec::new();
            for (edge, w, h, at) in [
                ("top", width, EDGE, (0, 0)),
                ("right", EDGE, height, (width - EDGE, 0)),
                ("bottom", width, EDGE, (0, height - EDGE)),
            ] {
                let mut strip = mount(
                    &catalog,
                    "zenith-frame",
                    &format!("@zenith/frame#{edge}"),
                    serde_json::json!({"strip": true}),
                );
                let mut settings = strip.settings.clone();
                Arc::make_mut(&mut settings).set_namespace(
                    "@zenith/frame",
                    serde_json::json!({"props":{"global":{"strip":true}},"surface":{"anchor":edge}}),
                );
                strip.apply_settings(&settings).unwrap();
                let pixels = render(&mut strip, &theme, w, h);
                assert_eq!(alpha(&pixels, w / 2, h / 2), 255, "{mode} {edge} strip");
                strips.push((pixels, at));
            }
            let rail = render(&mut bar, &theme, RAIL, height);
            let drawer = render(&mut dashboard, &theme, width - RAIL - EDGE, height - 2 * EDGE);
            let menu = render(&mut session, &theme, 400, height - 2 * EDGE);
            let toast = render(&mut toasts, &theme, 640, 480);
            let level = render(&mut osd, &theme, 200, height - 2 * EDGE);

            // The frame is solid at the screen edges, open in the middle and
            // rounds its inner corners: the corner pixel of the opening is
            // frame-coloured while a point one radius in is clear.
            assert_eq!(alpha(&frame, 0, 0), 255, "{mode} {width}");
            assert_eq!(alpha(&frame, width - 1, height - 1), 255);
            assert_eq!(alpha(&frame, width / 2, height / 2), 0);
            assert_eq!(alpha(&frame, RAIL + 1, EDGE + 1), 255);
            assert_eq!(alpha(&frame, RAIL + RADIUS, EDGE + RADIUS), 0);
            assert_eq!(alpha(&frame, width - EDGE - 2, height - EDGE - 2), 255);
            assert_eq!(alpha(&frame, RAIL + RADIUS, EDGE + 1), 0);
            let corner = &frame.data()[0..4];
            let expected = mesh_core_elements::style::Color::from_css(&surface_color).unwrap();
            assert_eq!(
                (corner[2], corner[1], corner[0]),
                (expected.r, expected.g, expected.b),
                "{mode}: the frame paints the theme surface"
            );
            assert_eq!(alpha(&rail, RAIL / 2, height / 2), 255, "{mode}: the bar is opaque");

            let bar_text = rendered_text(&bar);
            assert!(bar_text.iter().any(|text| text == "Field notes — Editor"), "{bar_text:?}");
            let drawer_text = rendered_text(&dashboard);
            for expected in ["Dashboard", "Media", "Performance", "19°C", "Bratislava", "Night train", "Studio session", "Mo", "Su"] {
                assert!(drawer_text.iter().any(|text| text == expected), "{expected} missing from {drawer_text:?}");
            }
            assert!(rendered_text(&toasts).iter().any(|text| text == "Design review"));
            let (_, _, drawer_w, drawer_h) = painted_bounds(&drawer).unwrap();
            assert!(drawer_w + RAIL + EDGE <= width, "{mode} {width}: dashboard {drawer_w} px overflows");
            assert!(drawer_h < height / 2, "{mode}: dashboard {drawer_h} px tall");

            let mut desktop = Desktop {
                width,
                height,
                pixels: vec![0; (width * height * 4) as usize],
            };
            desktop.place(&frame, (0, 0));
            for (strip, at) in &strips {
                desktop.place(strip, *at);
            }
            desktop.place(&rail, (0, 0));
            let mut session_view = Desktop {
                width,
                height,
                pixels: desktop.pixels.clone(),
            };
            let mut levels_view = Desktop {
                width,
                height,
                pixels: desktop.pixels.clone(),
            };
            desktop.place_drawer(&drawer, "top");
            desktop.place_drawer(&toast, "right-top");
            desktop.save(&format!("zenith-{mode}-dashboard"));
            session_view.place_drawer(&menu, "right");
            session_view.save(&format!("zenith-{mode}-session"));
            levels_view.place_drawer(&level, "right");
            levels_view.save(&format!("zenith-{mode}-levels"));
        }
    }
}

#[test]
fn zenith_dashboard_tabs_switch_pages() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let catalog = GlassCatalog::with_extra_modules(&MODULES);
    let theme = zenith_theme("dark");
    let mut dashboard = mount(&catalog, "zenith-dashboard", "@zenith/dashboard#default", serde_json::Value::Null);
    render(&mut dashboard, &theme, 1218, 780);
    for (tab, expected) in [
        ("tabMedia", "Platform four"),
        ("tabPerformance", "Storage"),
        ("tabHome", "Bratislava"),
    ] {
        dashboard.focused_key = Some(crate::component::testing::glass::reference(&dashboard, tab));
        dashboard
            .handle_input(
                &theme,
                1218,
                780,
                ComponentInput::KeyPressed {
                    key: "Enter".into(),
                    modifiers: Default::default(),
                },
            )
            .unwrap();
        render(&mut dashboard, &theme, 1218, 780);
        let text = rendered_text(&dashboard);
        assert!(text.iter().any(|label| label == expected), "{tab}: {text:?}");
    }
}

#[test]
fn zenith_dashboard_tab_key_moves_across_tabs() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let catalog = GlassCatalog::with_extra_modules(&MODULES);
    let theme = zenith_theme("dark");
    let mut dashboard = mount(&catalog, "zenith-dashboard", "@zenith/dashboard#default", serde_json::Value::Null);
    render(&mut dashboard, &theme, 1218, 780);

    let press = |dashboard: &mut FrontendSurfaceComponent, key: &str| {
        dashboard
            .handle_input(
                &theme,
                1218,
                780,
                ComponentInput::KeyPressed {
                    key: key.into(),
                    modifiers: Default::default(),
                },
            )
            .unwrap();
        render(dashboard, &theme, 1218, 780);
    };

    press(&mut dashboard, "Tab");
    assert_eq!(
        dashboard.focused_key.as_deref(),
        Some(crate::component::testing::glass::reference(&dashboard, "tabHome").as_str())
    );

    press(&mut dashboard, "Tab");
    assert_eq!(
        dashboard.focused_key.as_deref(),
        Some(crate::component::testing::glass::reference(&dashboard, "tabMedia").as_str())
    );
    press(&mut dashboard, "Enter");
    assert!(rendered_text(&dashboard).iter().any(|label| label == "Platform four"));

    press(&mut dashboard, "Tab");
    assert_eq!(
        dashboard.focused_key.as_deref(),
        Some(crate::component::testing::glass::reference(&dashboard, "tabPerformance").as_str())
    );
    press(&mut dashboard, "Enter");
    assert!(rendered_text(&dashboard).iter().any(|label| label == "Storage"));
}

#[test]
fn zenith_launcher_shift_tab_from_search_reaches_grid_control() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let catalog = GlassCatalog::with_extra_modules(&MODULES);
    let theme = zenith_theme("dark");
    let mut bar = mount(&catalog, "zenith-bar", "@zenith/bar#default", serde_json::Value::Null);
    render(&mut bar, &theme, RAIL, 1080);
    bar.focused_key = Some(crate::component::testing::glass::reference(&bar, "glassLauncher"));
    for (key, shift) in [("Enter", false), ("Tab", true)] {
        bar.handle_input(
            &theme,
            RAIL,
            1080,
            ComponentInput::KeyPressed {
                key: key.into(),
                modifiers: KeyModifiers { shift, ..Default::default() },
            },
        ).unwrap();
        render(&mut bar, &theme, RAIL, 1080);
    }
    let mut views = Vec::new();
    collect_class_token_nodes(bar.last_tree.as_ref().unwrap(), "view", &mut views);
    assert_eq!(bar.focus_visible_key.as_deref(), views[1].mesh_key());
}

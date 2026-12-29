use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use mesh_core_backend::BackendIdentity;
use mesh_core_elements::WidgetNode;
use mesh_core_elements::style::Color;
use mesh_core_render::{DisplayPaintCommand, RetainedDisplayList};
use mesh_core_wayland::{Edge, Layer, SurfaceIntent};

use crate::shell::types::{
    ComponentContext, ComponentError, CoreEvent, CoreRequest, ServiceEvent, ShellComponent,
    SurfaceExtent,
};
use crate::shell::{BackendRuntimeSlot, Shell};

const OUTPUT: (u32, u32) = (2880, 1800);
const GEOMETRY_PROVIDER: &str = "@mesh/hyprland-surface-geometry";

/// A component whose display list the test swaps and re-versions, counting
/// every full command-list read.
struct Sheet {
    surface_id: String,
    lists: Vec<Vec<DisplayPaintCommand>>,
    selected: Arc<AtomicUsize>,
    generation: Arc<AtomicU64>,
    reads: Arc<AtomicUsize>,
}

#[derive(Clone)]
struct SheetHandle {
    selected: Arc<AtomicUsize>,
    generation: Arc<AtomicU64>,
    reads: Arc<AtomicUsize>,
}

impl SheetHandle {
    fn select(&self, list: usize) {
        self.selected.store(list, Ordering::Relaxed);
    }

    fn bump(&self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
    }

    fn reads(&self) -> usize {
        self.reads.load(Ordering::Relaxed)
    }
}

impl ShellComponent for Sheet {
    fn id(&self) -> &str {
        &self.surface_id
    }

    fn surface_id(&self) -> &str {
        &self.surface_id
    }

    fn mount(&mut self, _ctx: ComponentContext) -> Result<Vec<CoreRequest>, ComponentError> {
        Ok(Vec::new())
    }

    fn handle_core_event(
        &mut self,
        _event: &CoreEvent,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        Ok(Vec::new())
    }

    fn handle_service_event(
        &mut self,
        _event: &ServiceEvent,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        Ok(Vec::new())
    }

    fn tick(&mut self) -> Result<Vec<CoreRequest>, ComponentError> {
        Ok(Vec::new())
    }

    fn render(
        &mut self,
        _surface: &mut dyn mesh_core_wayland::ShellSurface,
    ) -> Result<(), ComponentError> {
        Ok(())
    }

    fn paint(
        &mut self,
        _theme: &mesh_core_theme::Theme,
        _extent: SurfaceExtent,
        _canvas: &mut mesh_core_render::SurfaceCanvas,
        _scale: f32,
    ) -> Result<(), ComponentError> {
        Ok(())
    }

    fn initial_visibility(&self) -> Option<bool> {
        Some(true)
    }

    fn wants_render(&self) -> bool {
        false
    }

    fn theme_changed(&mut self) -> Result<(), ComponentError> {
        Ok(())
    }

    fn display_list_first_paint_command(&self) -> Option<&DisplayPaintCommand> {
        self.lists[self.selected.load(Ordering::Relaxed)].first()
    }

    fn display_list_paint_commands(&self) -> &[DisplayPaintCommand] {
        self.reads.fetch_add(1, Ordering::Relaxed);
        &self.lists[self.selected.load(Ordering::Relaxed)]
    }

    fn display_list_generation(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
    }
}

fn painted_box(id: u64, x: f32, y: f32, width: f32, height: f32) -> WidgetNode {
    let mut node = WidgetNode::new("box");
    node.id = id;
    node.layout.x = x;
    node.layout.y = y;
    node.layout.width = width;
    node.layout.height = height;
    node.computed_style.background_color = Color {
        r: 30,
        g: 40,
        b: 50,
        a: 120,
    };
    node
}

/// A surface-sized root holding `pills` glass panes of `children` painted
/// boxes each, laid out in a row.
fn glass_commands(
    size: (u32, u32),
    pills: usize,
    children: usize,
    blur: f32,
) -> Vec<DisplayPaintCommand> {
    let mut root = WidgetNode::new("box");
    root.id = 1;
    root.layout.width = size.0 as f32;
    root.layout.height = size.1 as f32;
    let mut next_id = 2;
    let pitch = size.0 as f32 / pills.max(1) as f32;
    for pill_index in 0..pills {
        let x = pill_index as f32 * pitch + 4.0;
        let mut pill = painted_box(next_id, x, 4.0, pitch - 8.0, size.1 as f32 - 8.0);
        next_id += 1;
        pill.computed_style.backdrop_filter.blur_radius = blur;
        let child_pitch = (pitch - 8.0) / children.max(1) as f32;
        for child in 0..children {
            pill.children.push(painted_box(
                next_id,
                x + child as f32 * child_pitch,
                6.0,
                child_pitch - 1.0,
                size.1 as f32 - 12.0,
            ));
            next_id += 1;
        }
        root.children.push(pill);
    }
    let mut list = RetainedDisplayList::default();
    list.update(&root, size.0, size.1, false, true);
    list.paint_commands().to_vec()
}

fn source_sheet_commands(size: (u32, u32)) -> Vec<DisplayPaintCommand> {
    let mut sheet = WidgetNode::new("box");
    sheet.id = 1;
    sheet.layout.width = size.0 as f32;
    sheet.layout.height = size.1 as f32;
    sheet.computed_style.backdrop_filter.refract = true;
    let mut list = RetainedDisplayList::default();
    list.set_refraction_source(true);
    list.update(&sheet, size.0, size.1, false, true);
    list.paint_commands().to_vec()
}

struct GlassDesk {
    shell: Shell,
    _runtime: tokio::runtime::Runtime,
    identity: BackendIdentity,
    handles: std::collections::HashMap<&'static str, SheetHandle>,
}

struct Layered {
    id: &'static str,
    surface: SurfaceIntent,
    layer: &'static str,
    bounds: (i32, i32, i32, i32),
    lists: Vec<Vec<DisplayPaintCommand>>,
}

impl GlassDesk {
    /// The shipped Glass layout on one output: a full-output wallpaper that
    /// is the backdrop source, a reserved top bar and bottom dock and a
    /// bottom-layer widget sheet reading it, and hidden panels.
    fn new(bar_pills: usize, bar_children: usize) -> Self {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let mut shell = Shell::new();
        shell.presentation_engine =
            mesh_core_presentation::PresentationEngine::testing_with_popup_support(false);
        shell.discover_modules();
        shell.resolve_modules().unwrap();
        let interface = crate::shell::surface_geometry::INTERFACE;
        let identity = BackendIdentity::new(1, 7);
        let (command_tx, _command_rx) =
            tokio::sync::mpsc::channel(mesh_core_backend::BACKEND_COMMAND_QUEUE_CAPACITY);
        let task = runtime.spawn(std::future::pending::<()>());
        shell.replace_backend_runtime(
            interface.into(),
            BackendRuntimeSlot {
                interface: interface.to_string(),
                provider_id: GEOMETRY_PROVIDER.to_string(),
                event_provider_id: Arc::new(std::sync::RwLock::new(GEOMETRY_PROVIDER.into())),
                identity: Arc::new(std::sync::RwLock::new(identity)),
                generation: 0,
                command_tx,
                settings_tx: tokio::sync::watch::channel(serde_json::json!({})).0,
                task: task.abort_handle(),
                tasks: None,
                observer: None,
            },
        );
        let anchored = |edge, layer, size: (u32, u32), zone, margins: (i32, i32)| SurfaceIntent {
            visible: true,
            width: size.0,
            height: size.1,
            edge: Some(edge),
            layer: Some(layer),
            exclusive_zone: zone,
            margin_top: margins.0,
            margin_bottom: margins.1,
            ..Default::default()
        };
        let hidden = |surface: SurfaceIntent| SurfaceIntent {
            visible: false,
            ..surface
        };
        let surfaces = [
            Layered {
                id: "@test/wallpaper",
                surface: anchored(Edge::Top, Layer::Background, (0, 0), -1, (0, 0)),
                layer: "background",
                bounds: (0, 0, 2880, 1800),
                lists: vec![source_sheet_commands(OUTPUT)],
            },
            Layered {
                id: "@test/bar",
                surface: anchored(Edge::Top, Layer::Top, (2846, 40), 52, (8, 0)),
                layer: "top",
                bounds: (17, 8, 2846, 40),
                lists: vec![
                    glass_commands((2846, 40), bar_pills, bar_children, 0.8),
                    glass_commands((2846, 40), bar_pills, bar_children, 2.0),
                ],
            },
            Layered {
                id: "@test/dock",
                surface: anchored(Edge::Bottom, Layer::Top, (700, 106), 117, (0, 11)),
                layer: "top",
                bounds: (1090, 1683, 700, 106),
                lists: vec![glass_commands((700, 106), 1, 30, 1.0)],
            },
            Layered {
                id: "@test/widgets",
                surface: anchored(Edge::Top, Layer::Bottom, (0, 600), 0, (490, 0)),
                layer: "bottom",
                bounds: (0, 542, 2880, 600),
                lists: vec![glass_commands((2880, 600), 4, 36, 1.2)],
            },
            Layered {
                id: "@test/launcher",
                surface: hidden(anchored(Edge::Top, Layer::Overlay, (900, 700), 0, (200, 0))),
                layer: "overlay",
                bounds: (990, 200, 900, 700),
                lists: vec![glass_commands((900, 700), 1, 300, 1.6)],
            },
            Layered {
                id: "@test/notifications",
                surface: hidden(anchored(Edge::Right, Layer::Top, (420, 0), 0, (0, 0))),
                layer: "top",
                bounds: (2460, 0, 420, 1800),
                lists: vec![glass_commands((420, 1800), 6, 30, 1.6)],
            },
        ];
        let own = std::process::id();
        let mut rows = Vec::new();
        let mut handles = std::collections::HashMap::new();
        for layered in surfaces {
            let handle = SheetHandle {
                selected: Arc::default(),
                generation: Arc::new(AtomicU64::new(1)),
                reads: Arc::default(),
            };
            shell.register_component(Box::new(Sheet {
                surface_id: layered.id.into(),
                lists: layered.lists,
                selected: handle.selected.clone(),
                generation: handle.generation.clone(),
                reads: handle.reads.clone(),
            }));
            handles.insert(layered.id, handle);
            let cfg = mesh_core_presentation::SurfaceConfig {
                namespace: layered.id.into(),
                ..Default::default()
            };
            shell
                .presentation_engine
                .configure(layered.id, cfg)
                .unwrap();
            assert!(
                shell
                    .presentation_engine
                    .testing_set_surface_output(layered.id, 17, true)
            );
            if layered.surface.visible {
                let (x, y, width, height) = layered.bounds;
                rows.push(serde_json::json!({
                    "output":"17", "namespace":layered.id, "pid":own, "layer":layered.layer,
                    "stack":0, "x":x, "y":y, "width":width, "height":height
                }));
            }
            shell.surfaces.insert(layered.id.into(), layered.surface);
        }
        shell
            .presentation_engine
            .testing_set_output_logical_size(17, OUTPUT);
        let mut desk = Self {
            shell,
            _runtime: runtime,
            identity,
            handles,
        };
        desk.publish_geometry(rows);
        desk
    }

    fn publish_geometry(&mut self, rows: Vec<serde_json::Value>) {
        let event = ServiceEvent::Updated {
            service: crate::shell::surface_geometry::INTERFACE.to_string(),
            source_module: GEOMETRY_PROVIDER.to_string(),
            payload: serde_json::json!({"available":true, "surfaces":rows}),
        };
        assert!(
            self.shell
                .record_latest_service_state_at_identity(&event, self.identity)
        );
    }

    /// Records each visible layer's current frame as its last painted one, as
    /// an idle shell has after its last paint.
    fn settle(&mut self) {
        for index in 0..self.shell.components.len() {
            let id = self.shell.components[index].surface_id.clone();
            let frame = self.shell.backdrop_frame(&id);
            self.shell.components[index].parent.last_wallpaper_frame = Some(frame);
            self.shell
                .presentation_engine
                .clear_surface_needs_full_redraw(&id);
        }
    }
}

fn median(samples: &mut [f64]) -> f64 {
    samples.sort_by(f64::total_cmp);
    samples[samples.len() / 2]
}

// cargo test -p mesh-core-shell --release --lib -- backdrop_eligibility_turn_cost --ignored --nocapture
#[test]
#[ignore = "release-only per-turn backdrop eligibility benchmark"]
fn backdrop_eligibility_turn_cost() {
    const TURNS: usize = 20_000;
    const SAMPLES: usize = 7;
    let image = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../docs/reference/shells/01-floating-widgets.png");
    for (pills, children) in [(12, 8), (24, 24)] {
        let mut desk = GlassDesk::new(pills, children);
        mesh_core_render::set_backdrop_image(Some(&image)).unwrap();
        let bar_commands = glass_commands((2846, 40), pills, children, 0.8).len();
        for id in ["@test/bar", "@test/dock", "@test/widgets"] {
            assert!(
                desk.shell.backdrop_frame(id).source_beneath,
                "{id} samples the wallpaper: {:?} {:?} {:?}",
                desk.shell.backdrop_frame(id),
                desk.shell.wallpaper_beneath_origin(id),
                desk.shell.reported_layer_bounds(id).map(|(_, b)| b),
            );
        }
        desk.settle();
        assert!(
            !desk.shell.components_have_ready_render_work(),
            "{:?}",
            desk.shell
                .components
                .iter()
                .map(|runtime| (
                    runtime.surface_id.clone(),
                    desk.shell.compositor_redraw_ready(runtime),
                    desk.shell.wallpaper_placement_changed(&runtime.parent),
                ))
                .collect::<Vec<_>>()
        );
        let mut per_turn = Vec::with_capacity(SAMPLES);
        for _ in 0..SAMPLES {
            let started = std::time::Instant::now();
            for _ in 0..TURNS {
                std::hint::black_box(desk.shell.components_have_ready_render_work());
            }
            per_turn.push(started.elapsed().as_nanos() as f64 / TURNS as f64);
        }
        let min = per_turn.iter().copied().fold(f64::INFINITY, f64::min);
        let max = per_turn.iter().copied().fold(0.0, f64::max);
        println!(
            "idle readiness check, bar {bar_commands} commands: median {:.0} ns/turn, range {min:.0}-{max:.0} ns over {SAMPLES} samples of {TURNS}",
            median(&mut per_turn)
        );
        for runtime in &mut desk.shell.components {
            runtime.parent.last_wallpaper_frame = None;
        }
        let started = std::time::Instant::now();
        for _ in 0..TURNS {
            std::hint::black_box(desk.shell.components_have_ready_render_work());
        }
        println!(
            "  same check without wallpaper tracking: {:.0} ns/turn",
            started.elapsed().as_nanos() as f64 / TURNS as f64
        );
    }
    mesh_core_render::set_backdrop_image(None).unwrap();
}

#[test]
fn backdrop_scans_rerun_only_when_their_inputs_change() {
    let mut desk = GlassDesk::new(4, 2);
    let (bar, wall) = ("@test/bar", "@test/wallpaper");
    let reads = |desk: &GlassDesk| (desk.handles[bar].reads(), desk.handles[wall].reads());
    let start = reads(&desk);
    let scan = |desk: &GlassDesk| desk.shell.wallpaper_beneath_origin(bar);

    assert_eq!(scan(&desk), Some((17.0, 8.0)));
    assert_eq!(reads(&desk), (start.0 + 1, start.1 + 1));
    assert_eq!(scan(&desk), Some((17.0, 8.0)));
    assert_eq!(
        reads(&desk),
        (start.0 + 1, start.1 + 1),
        "unchanged inputs reuse both scans"
    );

    desk.handles[bar].bump();
    assert_eq!(scan(&desk), Some((17.0, 8.0)));
    assert_eq!(
        reads(&desk),
        (start.0 + 2, start.1 + 1),
        "a new bar generation rescans the bar; the same glass extent keeps the wallpaper scan"
    );

    // A rebuilt list restarts at an already seen generation with new nodes,
    // and its wider blur reads a larger extent of the wallpaper.
    desk.handles[bar].select(1);
    assert_eq!(scan(&desk), Some((17.0, 8.0)));
    assert_eq!(reads(&desk), (start.0 + 3, start.1 + 2));

    desk.handles[wall].bump();
    assert_eq!(scan(&desk), Some((17.0, 8.0)));
    assert_eq!(
        reads(&desk),
        (start.0 + 3, start.1 + 3),
        "a new wallpaper generation"
    );

    let rows = |bar_y: i32, bar_width: i32| {
        let own = std::process::id();
        vec![
            serde_json::json!({"output":"17", "namespace":wall, "pid":own, "layer":"background",
                "stack":0, "x":0, "y":0, "width":2880, "height":1800}),
            serde_json::json!({"output":"17", "namespace":bar, "pid":own, "layer":"top",
                "stack":0, "x":17, "y":bar_y, "width":bar_width, "height":40}),
        ]
    };
    desk.publish_geometry(rows(10, 2846));
    assert_eq!(
        scan(&desk),
        Some((17.0, 10.0)),
        "a moved surface is re-placed"
    );
    assert_eq!(
        reads(&desk),
        (start.0 + 3, start.1 + 4),
        "the same extent reads a different wallpaper rect"
    );
    desk.publish_geometry(rows(10, 2000));
    assert_eq!(scan(&desk), Some((17.0, 10.0)));
    assert_eq!(
        reads(&desk).0,
        start.0 + 4,
        "a resized surface rescans its extent"
    );

    let settled = reads(&desk);
    desk.shell.core.surfaces.get_mut(wall).unwrap().visible = false;
    assert_eq!(scan(&desk), None, "a hidden wallpaper is not beneath");
    desk.shell.core.surfaces.get_mut(wall).unwrap().visible = true;
    desk.shell.surfaces.get_mut(bar).unwrap().exclusive_zone = 0;
    assert_eq!(scan(&desk), None, "an unreserved bar may cover windows");
    desk.shell.surfaces.get_mut(bar).unwrap().exclusive_zone = 52;
    assert_eq!(scan(&desk), Some((17.0, 10.0)));
    assert_eq!(
        reads(&desk),
        settled,
        "visibility and placement need no rescan"
    );
}

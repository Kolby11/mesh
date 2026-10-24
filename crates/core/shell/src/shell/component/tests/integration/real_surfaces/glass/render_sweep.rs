//! Render sweep probe: the real glass surfaces through the shell frame loop on
//! the testing backend, counting renders, in-frame repaints and presents per
//! surface for each discrete stimulus.
//
// cargo test -p mesh-core-shell --lib render_sweep -- --ignored --nocapture --test-threads=1

use super::*;
use crate::shell::Shell;
use crate::shell::runtime::profiling::CapturedRecord;
use mesh_core_debug::ProfilingStage;
use mesh_core_presentation::WindowEvent;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

const FRAME: Duration = Duration::from_millis(16);

struct Sweep {
    shell: Shell,
    ids: Vec<String>,
}

#[derive(Default, Debug, Clone)]
struct SurfaceCount {
    frames: usize,
    renders: usize,
    paints: usize,
    multi_paint_frames: usize,
    presents: usize,
    empty_damage_presents: usize,
    triggers: BTreeMap<String, usize>,
}

impl Sweep {
    fn boot(names: &[&str]) -> Self {
        let catalog = GlassCatalog::new();
        let mut shell = Shell::new();
        shell.presentation_engine =
            mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
        shell.presentation_engine.testing_report_configured_sizes();
        shell
            .presentation_engine
            .testing_set_output_size(1920, 1080);
        let mut ids = Vec::new();
        for name in names {
            let mut component = if *name == "settings" {
                real_frontend_module_component(
                    "@mesh/settings",
                    super::super::super::debug::settings_catalog(),
                )
            } else {
                catalog.mount(name)
            };
            for (service, payload) in services() {
                let _ = component.handle_service_event(&ServiceEvent::Updated {
                    service: service.into(),
                    source_module: "@test/glass-services".into(),
                    payload,
                });
            }
            ids.push(component.surface_id().to_owned());
            shell.register_component(Box::new(component));
        }
        shell.debug.profiling_enabled = true;
        let mut sweep = Self { shell, ids };
        for id in sweep.ids.clone() {
            sweep.request(CoreRequest::ShowSurface { surface_id: id });
        }
        sweep
    }

    fn request(&mut self, request: CoreRequest) {
        self.shell.enqueue_effects(std::iter::once(request));
    }

    /// One turn of `Shell::run`'s loop, without the wait.
    fn frame(&mut self) {
        let shell = &mut self.shell;
        shell.dispatch_wayland_inner().unwrap();
        let mut pending = shell.tick_components().unwrap();
        pending.extend(shell.complete_due_surface_transitions().unwrap());
        shell.enqueue_effects(std::mem::take(&mut pending));
        shell.process_effects();
        shell.render_components_inner().unwrap();
        shell.presentation_engine.finish_frame().unwrap();
    }

    /// Runs `frames` frames at 60 Hz and returns per-surface counts.
    fn run(&mut self, label: &str, frames: usize) -> BTreeMap<String, SurfaceCount> {
        self.shell.profiling.capture = Some(Vec::new());
        let damage_before = self
            .shell
            .presentation_engine
            .testing_presented_damage()
            .len();
        let mut counts: BTreeMap<String, SurfaceCount> = BTreeMap::new();
        let mut last_active = 0;
        for index in 0..frames {
            let started = Instant::now();
            self.frame();
            let records = self.shell.profiling.capture.replace(Vec::new()).unwrap();
            let mut per_frame: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();
            for record in &records {
                let CapturedRecord::Stage {
                    surface_id,
                    stage,
                    trigger,
                    ..
                } = record
                else {
                    continue;
                };
                let entry = per_frame.entry(short(surface_id)).or_default();
                let count = counts.entry(short(surface_id)).or_default();
                match stage {
                    ProfilingStage::TotalSurfaceRender => entry.0 += 1,
                    ProfilingStage::Paint => {
                        entry.1 += 1;
                        *count
                            .triggers
                            .entry(format!("paint:{}", trigger.as_deref().unwrap_or("-")))
                            .or_default() += 1;
                    }
                    ProfilingStage::PresentCommit => entry.2 += 1,
                    ProfilingStage::TreeBuild | ProfilingStage::Layout => {
                        *count
                            .triggers
                            .entry(format!(
                                "{}:{}",
                                stage.label(),
                                trigger.as_deref().unwrap_or("-")
                            ))
                            .or_default() += 1;
                    }
                    _ => {}
                }
            }
            if !per_frame.is_empty() {
                last_active = index + 1;
            }
            for (surface, (renders, paints, presents)) in per_frame {
                let count = counts.entry(surface).or_default();
                count.frames += usize::from(renders + paints + presents > 0);
                count.renders += renders;
                count.paints += paints;
                count.multi_paint_frames += usize::from(paints > 1);
                count.presents += presents;
            }
            std::thread::sleep(FRAME.saturating_sub(started.elapsed()));
        }
        for (surface, damage) in
            &self.shell.presentation_engine.testing_presented_damage()[damage_before..]
        {
            if damage.is_empty() {
                counts
                    .entry(short(surface))
                    .or_default()
                    .empty_damage_presents += 1;
            }
        }
        self.shell.profiling.capture = None;
        eprintln!("\n== {label} ({frames} frames, last active frame {last_active})");
        for (surface, count) in &counts {
            eprintln!(
                "  {surface:<22} frames {:>3} renders {:>3} paints {:>3} multi-paint {:>2} presents {:>3} empty-damage {:>2} {:?}",
                count.frames,
                count.renders,
                count.paints,
                count.multi_paint_frames,
                count.presents,
                count.empty_damage_presents,
                count.triggers
            );
        }
        counts
    }

    fn id(&self, short_name: &str) -> String {
        self.ids
            .iter()
            .find(|id| id.ends_with(short_name))
            .unwrap()
            .clone()
    }

    fn tree(&self, short_name: &str) -> &WidgetNode {
        let id = self.id(short_name);
        self.shell
            .components
            .iter()
            .find(|runtime| runtime.surface_id == id)
            .and_then(|runtime| runtime.component.last_widget_tree())
            .unwrap()
    }

    fn center_of_ref(&self, short_name: &str, name: &str) -> Option<(f32, f32)> {
        let tree = self.tree(short_name);
        let key = first_node_with_ref(tree, name)?.mesh_key()?;
        let (l, t, r, b) = find_node_bounds_by_key(tree, key, 0.0, 0.0)?;
        Some(((l + r) / 2.0, (t + b) / 2.0))
    }

    fn pointer(
        &mut self,
        short_name: &str,
        event: impl FnOnce(std::sync::Arc<str>) -> WindowEvent,
    ) {
        let id: std::sync::Arc<str> = self.id(short_name).as_str().into();
        self.shell.pending_wayland_events.push_back(event(id));
    }

    fn inject(&mut self, service: &str, payload: serde_json::Value) {
        let requests = self
            .shell
            .broadcast_service_event(ServiceEvent::Updated {
                service: service.into(),
                source_module: "@test/glass-services".into(),
                payload,
            })
            .unwrap();
        self.shell.enqueue_effects(requests);
    }
}

fn short(id: &str) -> String {
    id.rsplit('/').next().unwrap_or(id).to_owned()
}

fn services() -> Vec<(&'static str, serde_json::Value)> {
    vec![
        ("mesh.apps", glass_apps_payload(10, 40)),
        (
            "mesh.system",
            serde_json::json!({"available":true,"cpu":37,"memory_used":5.2,"memory_total":16.0,"uptime":93_784}),
        ),
        (
            "mesh.audio",
            serde_json::json!({"available":true,"percent":50,"muted":false}),
        ),
        (
            "mesh.brightness",
            serde_json::json!({"available":true,"level":70}),
        ),
        (
            "mesh.power",
            serde_json::json!({"available":true,"level":80,"charging":false}),
        ),
        (
            "mesh.network",
            serde_json::json!({"available":true,"connectivity":"full","kind":"wifi","wifi_enabled":true,"ssid":"home","signal":70}),
        ),
    ]
}

fn refs(node: &WidgetNode, out: &mut Vec<String>) {
    if let Some(r) = node.attributes.get(mesh_core_elements::Prop::Ref) {
        out.push(r.to_string());
    }
    node.children.iter().for_each(|child| refs(child, out));
}

#[test]
#[ignore = "render sweep probe"]
fn render_sweep() {
    let mut sweep = Sweep::boot(&[
        "glass-bar",
        "glass-dock",
        "glass-dashboard",
        "glass-wallpapers",
    ]);
    sweep.run("boot", 150);
    sweep.run("idle", 120);

    for (service, payload) in [
        (
            "mesh.audio",
            serde_json::json!({"available":true,"percent":51,"muted":false}),
        ),
        (
            "mesh.system",
            serde_json::json!({"available":true,"cpu":38,"memory_used":5.2,"memory_total":16.0,"uptime":93_785}),
        ),
        (
            "mesh.power",
            serde_json::json!({"available":true,"level":79,"charging":false}),
        ),
        (
            "mesh.brightness",
            serde_json::json!({"available":true,"level":71}),
        ),
        ("mesh.apps", glass_apps_payload(10, 41)),
    ] {
        sweep.inject(service, payload.clone());
        sweep.run(&format!("service {service} changed"), 40);
        sweep.inject(service, payload);
        sweep.run(&format!("service {service} identical repeat"), 40);
    }

    let mut bar_refs = Vec::new();
    refs(sweep.tree("glass-bar"), &mut bar_refs);
    eprintln!("bar refs: {bar_refs:?}");
    let mut dock_refs = Vec::new();
    refs(sweep.tree("glass-dock"), &mut dock_refs);
    eprintln!("dock refs: {dock_refs:?}");

    for (surface, name) in [("glass-dock", "app-2"), ("glass-dock", "app-3")] {
        let Some((x, y)) = sweep.center_of_ref(surface, name) else {
            eprintln!("no {name} in {surface}");
            continue;
        };
        sweep.pointer(surface, |surface_id| WindowEvent::PointerMove {
            surface_id,
            x,
            y,
        });
        sweep.run(&format!("hover {surface} {name}"), 60);
        sweep.pointer(surface, |surface_id| WindowEvent::PointerMove {
            surface_id,
            x: x + 1.0,
            y,
        });
        sweep.run(&format!("1px move within {surface} {name}"), 30);
    }
    sweep.pointer("glass-dock", |surface_id| WindowEvent::PointerLeave {
        surface_id,
    });
    sweep.run("leave dock", 60);

    for name in bar_refs.iter().take(12).cloned().collect::<Vec<_>>() {
        let Some((x, y)) = sweep.center_of_ref("glass-bar", &name) else {
            continue;
        };
        sweep.pointer("glass-bar", |surface_id| WindowEvent::PointerMove {
            surface_id,
            x,
            y,
        });
        sweep.run(&format!("hover bar {name}"), 45);
        for pressed in [true, false] {
            sweep.pointer("glass-bar", |surface_id| WindowEvent::PointerButton {
                surface_id,
                x,
                y,
                button: mesh_core_presentation::PRIMARY_POINTER_BUTTON,
                pressed,
            });
        }
        sweep.run(&format!("click bar {name}"), 60);
        sweep.run(&format!("after click bar {name} (idle)"), 30);
        // Escape closes whatever the click opened.
        sweep.pointer("glass-bar", |surface_id| WindowEvent::PointerButton {
            surface_id,
            x,
            y,
            button: mesh_core_presentation::PRIMARY_POINTER_BUTTON,
            pressed: true,
        });
        sweep.pointer("glass-bar", |surface_id| WindowEvent::PointerButton {
            surface_id,
            x,
            y,
            button: mesh_core_presentation::PRIMARY_POINTER_BUTTON,
            pressed: false,
        });
        sweep.run(&format!("click bar {name} again"), 60);
        sweep.pointer("glass-bar", |surface_id| WindowEvent::PointerLeave {
            surface_id,
        });
        sweep.run(&format!("leave bar after {name}"), 45);
    }

    let dashboard = sweep.id("glass-dashboard");
    sweep.request(CoreRequest::HideSurface {
        surface_id: dashboard.clone(),
    });
    sweep.run("hide dashboard", 60);
    sweep.request(CoreRequest::ShowSurface {
        surface_id: dashboard.clone(),
    });
    sweep.run("show dashboard", 60);
    sweep.run("dashboard idle", 60);
    sweep.request(CoreRequest::HideSurface {
        surface_id: dashboard,
    });
    sweep.run("hide dashboard again", 60);
    sweep.run("final idle", 120);
}

impl Sweep {
    fn bar_popovers(&self) -> usize {
        let id = self.id("glass-bar");
        self.shell
            .components
            .iter()
            .find(|runtime| runtime.surface_id == id)
            .map_or(0, |runtime| {
                runtime
                    .children
                    .iter()
                    .filter(|child| child.kind == crate::shell::types::ChildSurfaceKind::Popover)
                    .count()
            })
    }

    fn click_bar(&mut self, name: &str) {
        let (x, y) = self.center_of_ref("glass-bar", name).unwrap();
        self.pointer("glass-bar", |surface_id| WindowEvent::PointerMove {
            surface_id,
            x,
            y,
        });
        for pressed in [true, false] {
            self.pointer("glass-bar", |surface_id| WindowEvent::PointerButton {
                surface_id,
                x,
                y,
                button: mesh_core_presentation::PRIMARY_POINTER_BUTTON,
                pressed,
            });
        }
    }

    /// Clicks `name` to open its popover, lets it settle, clicks again, and
    /// returns how many frames the popover surface stayed mapped after the
    /// close.
    fn popover_close_frames(&mut self, name: &str) -> usize {
        self.click_bar(name);
        for _ in 0..60 {
            self.frame();
            std::thread::sleep(FRAME);
        }
        assert_eq!(self.bar_popovers(), 1, "{name} opened no popover");
        self.click_bar(name);
        for frame in 1..=120 {
            self.frame();
            if self.bar_popovers() == 0 {
                return frame;
            }
            std::thread::sleep(FRAME);
        }
        panic!("{name}'s popover never closed");
    }
}

/// A closing popover stays mapped only while its exit animates. The profile
/// menu inherits a 240 ms opacity transition from the theme but has no exit
/// rule, so nothing animates and it unmaps once its exiting frame has painted;
/// the calendar's exit rule still plays.
#[test]
fn closing_popovers_unmap_when_their_exit_stops_animating() {
    let mut sweep = Sweep::boot(&["glass-bar"]);
    for _ in 0..60 {
        sweep.frame();
    }

    let menu = sweep.popover_close_frames("profileButton");
    assert!(
        menu <= 2,
        "the profile menu stayed mapped for {menu} frames"
    );

    let calendar = sweep.popover_close_frames("glassCalendar");
    assert!(
        calendar >= 3,
        "the calendar's exit must play, but it unmapped after {calendar} frames"
    );
}

//! Live scroll and resize load: the real `Shell` under the `glass` profile on
//! the compositor in `WAYLAND_DISPLAY`. Settings is scrolled down and up with
//! touchpad and wheel input, then promoted to a window that Hyprland resizes
//! through its IPC socket. Each workload reports main-thread render cost,
//! presented-frame cadence and display latency.

use super::*;

/// Matches the 120 Hz panels this is tuned on; slower panels still report
/// their own cadence.
const INPUT_INTERVAL: Duration = Duration::from_millis(8);
const FINGER_EVENTS: u32 = 120;
const FINGER_DELTA: f32 = 6.0;
const WHEEL_NOTCHES: u32 = 14;
const WHEEL_INTERVAL: Duration = Duration::from_millis(45);
const SCROLL_TAIL: Duration = Duration::from_millis(900);
const RESIZE_STEPS: u32 = 150;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    Boot,
    Open,
    Page,
    Point,
    Scroll(usize),
    Promote,
    Resize,
    Done,
}

/// (name, finger?, delta sign) — finger scrolls with momentum, wheel notches.
const SCROLLS: [(&str, bool, f32); 4] = [
    ("settings_finger_down", true, -1.0),
    ("settings_finger_up", true, 1.0),
    ("settings_wheel_down", false, -1.0),
    ("settings_wheel_up", false, 1.0),
];

struct Load {
    phase: Phase,
    phase_started: Instant,
    next_at: Instant,
    counter: u32,
    stage: u8,
    surface: String,
    point: (f32, f32),
    resizer: Option<std::thread::JoinHandle<Result<(), String>>>,
    outcome: Rc<RefCell<Outcome>>,
}

fn hyprland_socket() -> Option<std::path::PathBuf> {
    let signature = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
    Some(
        std::path::PathBuf::from(runtime)
            .join("hypr")
            .join(signature)
            .join(".socket.sock"),
    )
}

fn hyprctl(command: &str) -> Result<String, String> {
    use std::io::{Read, Write};
    let path = hyprland_socket().ok_or("not running under Hyprland")?;
    let mut stream = std::os::unix::net::UnixStream::connect(path).map_err(|e| e.to_string())?;
    stream
        .write_all(command.as_bytes())
        .map_err(|e| e.to_string())?;
    let mut reply = String::new();
    stream
        .read_to_string(&mut reply)
        .map_err(|e| e.to_string())?;
    if reply.trim() != "ok" {
        return Err(format!("{command}: {reply}"));
    }
    Ok(reply)
}

fn resize_command(pid: u32, width: f32, height: f32) -> String {
    format!(
        r#"dispatch hl.dsp.window.resize({{ x = {}, y = {}, window = "pid:{pid}" }})"#,
        width.round(),
        height.round()
    )
}

/// The Settings navigation item for the Appearance page, in English or the
/// sandbox's Slovak locale.
pub(super) fn appearance_nav_center(tree: &WidgetNode) -> Option<(f32, f32)> {
    ["Appearance", "Vzhľad"]
        .into_iter()
        .find_map(|label| nav_item_center(tree, label))
}

#[test]
fn appearance_navigation_recovers_after_filtering_and_resizing() {
    let mut settings = real_frontend_module_component("@mesh/settings", settings_catalog());
    let theme = default_theme();
    for (width, height, filter) in [
        (920, 700, None),
        (920, 700, Some("no-matching-category-983")),
        (920, 700, Some("")),
        (920, 700, Some("no-matching-category-983")),
        (1100, 900, Some("")),
        (920, 700, None),
    ] {
        if let Some(text) = filter {
            invoke_handler(
                &mut settings,
                "__mesh_embed__::@mesh/settings::onSearch",
                &[serde_json::json!(text)],
            )
            .unwrap();
        }
        let mut buffer = PixelBuffer::new(width, height);
        settings
            .paint_raster(&theme, SurfaceExtent::unpadded(width, height), &mut buffer, 1.0)
            .unwrap();
        let tree = settings.last_widget_tree().unwrap();
        let center = appearance_nav_center(tree);
        assert_eq!(settings_search_active(tree), !filter.unwrap_or_default().is_empty());
        assert_eq!(
            center.is_some(),
            filter.unwrap_or_default().is_empty(),
            "at {width}×{height}, filter {filter:?}, titles {:?}",
            nav_titles(tree)
        );
    }
}

/// The text of every Settings navigation title, for a failure message.
pub(super) fn nav_titles(tree: &WidgetNode) -> Vec<String> {
    fn collect(node: &WidgetNode, titles: &mut Vec<String>) {
        if node.class_tokens().iter().any(|class| class == "nav-title") {
            titles.push(node.attributes.get(Prop::Content).cloned().unwrap_or_default());
        }
        for child in &node.children {
            collect(child, titles);
        }
    }
    let mut titles = Vec::new();
    collect(tree, &mut titles);
    titles
}

fn settings_search_active(tree: &WidgetNode) -> bool {
    first_node_with_class_token(tree, "sidebar-search")
        .and_then(|input| input.attributes.get(Prop::Value))
        .is_some_and(|query| !query.is_empty())
}

fn nav_item_center(tree: &WidgetNode, label: &str) -> Option<(f32, f32)> {
    fn labelled(node: &WidgetNode, label: &str) -> bool {
        [Prop::Content, Prop::Title]
            .into_iter()
            .any(|prop| node.attributes.get(prop).is_some_and(|text| text.contains(label)))
            || node
                .accessibility
                .label
                .as_deref()
                .is_some_and(|text| text.contains(label))
            || node.children.iter().any(|child| labelled(child, label))
    }
    fn find<'a>(node: &'a WidgetNode, label: &str) -> Option<&'a WidgetNode> {
        let is_item = node
            .attributes
            .get(Prop::Class)
            .is_some_and(|class| class.split_whitespace().any(|t| t == "settings-nav-item"));
        if is_item && labelled(node, label) {
            return Some(node);
        }
        node.children.iter().find_map(|child| find(child, label))
    }
    let item = find(tree, label)?;
    let Some(key) = item.mesh_key() else {
        eprintln!("nav item {label:?} has no mesh key");
        return None;
    };
    let Some((l, t, r, b)) = find_node_bounds_by_key(tree, key, 0.0, 0.0) else {
        eprintln!(
            "nav item {label:?} ({key}) has no bounds, layout {:?}, hidden {}, display {:?}, search active {}",
            item.layout,
            item.attributes.flag(Prop::Hidden),
            item.computed_style.display,
            settings_search_active(tree),
        );
        return None;
    };
    Some(((l + r) / 2.0, (t + b) / 2.0))
}

impl Load {
    fn enter(&mut self, phase: Phase, at: Instant) {
        self.phase = phase;
        self.phase_started = at;
        self.next_at = at;
        self.counter = 0;
        self.stage = 0;
    }

    fn fail(&mut self, shell: &mut Shell, message: String) -> ReplayStep {
        self.outcome.borrow_mut().failure.get_or_insert(message);
        shell.enqueue_effects(std::iter::once(CoreRequest::Shutdown));
        self.phase = Phase::Done;
        ReplayStep { wake_at: None }
    }

    fn records<'a>(&self, shell: &'a Shell) -> &'a [CapturedRecord] {
        shell.profiling.capture.as_deref().unwrap_or(&[])
    }

    fn tree<'a>(&self, shell: &'a Shell) -> Option<&'a WidgetNode> {
        shell
            .components
            .iter()
            .find(|runtime| *runtime.surface_id == *self.surface)
            .and_then(|runtime| runtime.component.last_widget_tree())
    }

    fn close_window(&self, name: &'static str, end: Instant) {
        self.outcome
            .borrow_mut()
            .windows
            .push((name, self.phase_started, end));
    }

    fn quiet_since(&self, shell: &Shell, quiet: Duration, now: Instant) -> bool {
        self.records(shell)
            .iter()
            .rev()
            .find_map(|record| match record {
                CapturedRecord::Stage {
                    at,
                    stage: ProfilingStage::TotalSurfaceRender,
                    surface_id,
                    ..
                } if !surface_id.contains("glass-bar") => Some(*at),
                _ => None,
            })
            .is_none_or(|at| now - at > quiet)
    }

    fn step(&mut self, shell: &mut Shell) -> ReplayStep {
        let now = Instant::now();
        if self.phase == Phase::Done {
            return ReplayStep { wake_at: None };
        }
        if self.outcome.borrow().started.is_none() {
            let Some(id) = shell
                .components
                .iter()
                .find(|runtime| runtime.surface_id.contains("settings"))
                .map(|runtime| runtime.surface_id.to_string())
            else {
                return self.fail(shell, "the glass profile has no settings surface".into());
            };
            self.surface = id;
            {
                let mut outcome = self.outcome.borrow_mut();
                outcome.started = Some(now);
                outcome.gpu = shell.presentation_engine.gpu_canvas_available();
                outcome
                    .surfaces
                    .insert("settings", self.surface.clone());
            }
            shell.profiling.capture = Some(Vec::new());
            shell.enqueue_effects(std::iter::once(CoreRequest::ToggleDebugProfiling));
            for (interface, payload) in fixed_service_state() {
                match shell.broadcast_service_event(service(interface, payload)) {
                    Ok(requests) => shell.enqueue_effects(requests),
                    Err(error) => return self.fail(shell, format!("{interface}: {error}")),
                }
            }
            self.phase_started = now;
        }
        if now < self.next_at {
            return ReplayStep {
                wake_at: Some(self.next_at),
            };
        }
        let surface_id: Arc<str> = self.surface.as_str().into();

        match self.phase {
            Phase::Boot => {
                let elapsed = now - self.phase_started;
                if elapsed > BOOT_LIMIT {
                    return self.fail(shell, "boot did not settle".into());
                }
                if elapsed > BOOT_MIN && self.quiet_since(shell, QUIET, now) {
                    self.enter(Phase::Open, now);
                }
            }
            Phase::Open => match self.stage {
                0 => {
                    shell.enqueue_effects(std::iter::once(CoreRequest::ShowSurface {
                        surface_id: self.surface.clone(),
                    }));
                    self.stage = 1;
                }
                1 if first_present_after(
                    self.records(shell),
                    &self.surface,
                    self.phase_started,
                    self.outcome.borrow().gpu,
                )
                .is_some() =>
                {
                    self.stage = 2;
                    self.next_at = now + SETTLE_AFTER_OPEN;
                }
                1 if now - self.phase_started > OPEN_LIMIT => {
                    return self.fail(shell, "settings never presented".into());
                }
                2 => self.enter(Phase::Page, now),
                _ => {}
            },
            Phase::Page => {
                // Appearance is the longest page.
                let Some((x, y)) = self.tree(shell).and_then(|t| appearance_nav_center(t))
                else {
                    let titles = self.tree(shell).map(nav_titles).unwrap_or_default();
                    return self.fail(
                        shell,
                        format!("Settings has no Appearance nav item; nav titles: {titles:?}"),
                    );
                };
                let events = &mut shell.pending_wayland_events;
                events.push_back(WindowEvent::PointerMove {
                    surface_id: surface_id.clone(),
                    x,
                    y,
                });
                for pressed in [true, false] {
                    events.push_back(WindowEvent::PointerButton {
                        surface_id: surface_id.clone(),
                        x,
                        y,
                        button: mesh_core_presentation::PRIMARY_POINTER_BUTTON,
                        pressed,
                    });
                }
                self.enter(Phase::Point, now + Duration::from_millis(2500));
            }
            Phase::Point => {
                let Some(point) = self.tree(shell).and_then(scroll_point) else {
                    return self.fail(shell, "Settings has no scrollable page point".into());
                };
                self.point = point;
                shell
                    .pending_wayland_events
                    .push_back(WindowEvent::PointerMove {
                        surface_id,
                        x: point.0,
                        y: point.1,
                    });
                self.enter(Phase::Scroll(0), now + GAP * 2);
            }
            Phase::Scroll(index) => {
                let (name, finger, sign) = SCROLLS[index];
                let (events, interval) = if finger {
                    (FINGER_EVENTS, INPUT_INTERVAL)
                } else {
                    (WHEEL_NOTCHES, WHEEL_INTERVAL)
                };
                if self.counter < events {
                    let (x, y) = self.point;
                    shell.pending_wayland_events.push_back(if finger {
                        WindowEvent::TwoFingerScroll {
                            surface_id,
                            x,
                            y,
                            dx: 0.0,
                            dy: sign * FINGER_DELTA,
                        }
                    } else {
                        WindowEvent::Scroll {
                            surface_id,
                            x,
                            y,
                            dx: 0.0,
                            dy: sign * mesh_core_wayland::WHEEL_AXIS_UNITS_PER_DETENT,
                        }
                    });
                    self.counter += 1;
                    self.next_at = self.phase_started + interval * self.counter;
                } else if self.stage == 0 {
                    self.stage = 1;
                    self.next_at = now + SCROLL_TAIL;
                } else {
                    self.close_window(name, now);
                    let next = if index + 1 < SCROLLS.len() {
                        Phase::Scroll(index + 1)
                    } else {
                        Phase::Promote
                    };
                    self.enter(next, now + GAP);
                }
            }
            Phase::Promote => match self.stage {
                0 => {
                    shell.enqueue_effects([
                        CoreRequest::HideSurface {
                            surface_id: self.surface.clone(),
                        },
                        CoreRequest::ToggleSurfaceRole {
                            surface_id: self.surface.clone(),
                        },
                    ]);
                    self.stage = 1;
                    self.next_at = now + GAP * 2;
                }
                1 => {
                    self.phase_started = now;
                    shell.enqueue_effects(std::iter::once(CoreRequest::ShowSurface {
                        surface_id: self.surface.clone(),
                    }));
                    self.stage = 2;
                }
                2 if first_present_after(
                    self.records(shell),
                    &self.surface,
                    self.phase_started,
                    self.outcome.borrow().gpu,
                )
                .is_some() =>
                {
                    let pid = std::process::id();
                    if let Err(error) = hyprctl(&format!(r#"dispatch hl.dsp.window.float({{ action = "set", window = "pid:{pid}" }})"#))
                        .and_then(|_| hyprctl(&resize_command(pid, 1100.0, 900.0)))
                        .and_then(|_| hyprctl(&format!(r#"dispatch hl.dsp.window.move({{ x = 600, y = 300, window = "pid:{pid}" }})"#)))
                    {
                        return self.fail(shell, format!("hyprctl: {error}"));
                    }
                    self.stage = 3;
                    self.next_at = now + SETTLE_AFTER_OPEN;
                }
                2 if now - self.phase_started > OPEN_LIMIT => {
                    return self.fail(shell, "settings window never presented".into());
                }
                3 => self.enter(Phase::Resize, now),
                _ => {}
            },
            Phase::Resize => match self.stage {
                0 => {
                    let pid = std::process::id();
                    // A drag resize: the compositor configures once per
                    // pointer motion. Driven off the shell thread so the
                    // IPC round trips do not perturb the frames measured.
                    self.resizer = Some(std::thread::spawn(move || {
                        let started = Instant::now();
                        for step in 0..RESIZE_STEPS {
                            let phase = step as f32 / RESIZE_STEPS as f32 * std::f32::consts::TAU;
                            let width = 1100.0 + 260.0 * phase.sin();
                            let height = 900.0 - 180.0 * (phase * 0.5).sin();
                            hyprctl(&resize_command(pid, width, height))?;
                            let due = started + INPUT_INTERVAL * (step + 1);
                            std::thread::sleep(due.saturating_duration_since(Instant::now()));
                        }
                        Ok(())
                    }));
                    self.stage = 1;
                    self.next_at = now + INPUT_INTERVAL;
                }
                1 => {
                    if self.resizer.as_ref().is_some_and(|r| r.is_finished()) {
                        let result = self.resizer.take().unwrap().join().unwrap();
                        if let Err(error) = result {
                            return self.fail(shell, format!("resize driver: {error}"));
                        }
                        self.stage = 2;
                        self.next_at = now + SCROLL_TAIL;
                    } else {
                        self.next_at = now + INPUT_INTERVAL;
                    }
                }
                _ => {
                    self.close_window("settings_window_resize", now);
                    shell.enqueue_effects([
                        CoreRequest::HideSurface {
                            surface_id: self.surface.clone(),
                        },
                        CoreRequest::Shutdown,
                    ]);
                    self.phase = Phase::Done;
                    return ReplayStep { wake_at: None };
                }
            },
            Phase::Done => {}
        }
        ReplayStep {
            wake_at: Some(self.next_at.clamp(now, now + Duration::from_millis(50))),
        }
    }
}

fn presented_cadence(
    records: &[CapturedRecord],
    workload: &str,
    surface: &str,
    from: Instant,
    to: Instant,
    gpu: bool,
) {
    let name = format!("live_{workload}_{}", slug(surface));
    let presents: Vec<Instant> = records
        .iter()
        .filter_map(|record| match record {
            CapturedRecord::SceneCompletion {
                at,
                surface_id,
                presented: true,
            } if gpu && surface_id == surface && (from..to).contains(at) => Some(*at),
            CapturedRecord::Stage {
                at,
                surface_id,
                stage: ProfilingStage::PresentCommit,
                ..
            } if !gpu && surface_id == surface && (from..to).contains(at) => Some(*at),
            _ => None,
        })
        .collect();
    metric(&format!("{name}_presents"), presents.len() as f64);
    let mut intervals: Vec<f64> = presents
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).as_secs_f64() * 1000.0)
        .collect();
    if !intervals.is_empty() {
        let over = |limit: f64| intervals.iter().filter(|&&ms| ms > limit).count() as f64;
        metric(&format!("{name}_present_gaps_over_12ms"), over(12.5));
        metric(&format!("{name}_present_gaps_over_25ms"), over(25.0));
        intervals.sort_by(f64::total_cmp);
        metric(&format!("{name}_present_interval_p50_ms"), percentile(&intervals, 0.5));
        metric(&format!("{name}_present_interval_p90_ms"), percentile(&intervals, 0.9));
        metric(
            &format!("{name}_present_interval_max_ms"),
            *intervals.last().unwrap(),
        );
    }
    let mut latency: Vec<f64> = records
        .iter()
        .filter_map(|record| match record {
            CapturedRecord::Stage {
                at,
                surface_id,
                stage: ProfilingStage::DisplayLatency,
                micros,
                trigger,
            } if surface_id == surface
                && (from..to).contains(at)
                && trigger.as_deref() != Some("discarded") =>
            {
                Some(*micros as f64 / 1000.0)
            }
            _ => None,
        })
        .collect();
    if !latency.is_empty() {
        latency.sort_by(f64::total_cmp);
        metric(&format!("{name}_display_latency_p50_ms"), percentile(&latency, 0.5));
        metric(&format!("{name}_display_latency_p90_ms"), percentile(&latency, 0.9));
    }
    let mut render: Vec<f64> = frames_in(records, surface, from, to).render_ms;
    if !render.is_empty() {
        render.sort_by(f64::total_cmp);
        metric(&format!("{name}_render_p99_ms"), percentile(&render, 0.99));
        metric(&format!("{name}_render_max_ms"), *render.last().unwrap());
        metric(
            &format!("{name}_render_over_8ms"),
            render.iter().filter(|&&ms| ms > 8.33).count() as f64,
        );
    }
}

// cargo test -p mesh-core-shell --release --features gpu --lib live_scroll_resize_load -- --ignored --nocapture --test-threads=1
#[test]
#[ignore = "live compositor: scrolls and resizes the real Settings surface"]
fn live_scroll_resize_load() {
    assert!(!cfg!(debug_assertions), "run with --release");
    if !compositor_reachable() {
        eprintln!("skipping live load: no reachable compositor on WAYLAND_DISPLAY");
        return;
    }
    if hyprland_socket().is_none() {
        eprintln!("skipping live load: the window resize workload needs Hyprland");
        return;
    }
    let _sandbox = Sandbox::new();
    let mut shell = new_live_shell();
    if !shell.presentation_engine.supports_blocking_dispatch() {
        eprintln!("skipping live load: the Wayland surface backend did not initialise");
        return;
    }
    shell
        .presentation_engine
        .set_layer_namespace_suffix(REPLAY_NAMESPACE_SUFFIX);
    let now = Instant::now();
    let outcome = Rc::new(RefCell::new(Outcome::default()));
    let mut load = Load {
        phase: Phase::Boot,
        phase_started: now,
        next_at: now,
        counter: 0,
        stage: 0,
        surface: String::new(),
        point: (0.0, 0.0),
        resizer: None,
        outcome: Rc::clone(&outcome),
    };
    shell.replay = Some(ReplayHarness {
        suppress_backends: true,
        driver: Box::new(move |shell| load.step(shell)),
        wake_at: None,
    });
    shell.run().expect("the load shell must exit cleanly");

    let outcome = outcome.borrow();
    if let Some(failure) = &outcome.failure {
        panic!("live load failed: {failure}");
    }
    eprintln!("raster path: {}", shell.presentation_engine.render_path());
    let records = shell.profiling.capture.clone().unwrap_or_default();
    let surface = outcome.surfaces["settings"].clone();
    for (name, from, to) in &outcome.windows {
        eprintln!("window {name}: {from:?} .. {to:?}");
        report_window(&records, name, *from, *to);
        presented_cadence(&records, name, &surface, *from, *to, outcome.gpu);
        if std::env::var_os("MESH_LOAD_TRIGGERS").is_some() {
            let mut triggers = BTreeMap::<(String, String), (u32, u64)>::new();
            for record in &records {
                if let CapturedRecord::Stage {
                    at,
                    surface_id,
                    stage,
                    micros,
                    trigger,
                } = record
                    && *surface_id == surface
                    && (*from..*to).contains(at)
                {
                    let entry = triggers
                        .entry((stage.label().to_string(), trigger.clone().unwrap_or_default()))
                        .or_default();
                    entry.0 += 1;
                    entry.1 += micros;
                }
            }
            for ((stage, trigger), (count, micros)) in triggers {
                eprintln!("  {name} {stage} [{trigger}] x{count} {:.2} ms", micros as f64 / 1000.0);
            }
        }
    }
}

/// CPU time this thread has used, from `/proc/thread-self/stat`.
fn thread_cpu_time() -> Duration {
    let stat = std::fs::read_to_string("/proc/thread-self/stat").unwrap_or_default();
    let fields: Vec<&str> = stat
        .rsplit_once(')')
        .map(|(_, rest)| rest.split_whitespace().collect())
        .unwrap_or_default();
    let ticks = |index: usize| fields.get(index).and_then(|f| f.parse::<u64>().ok()).unwrap_or(0);
    // utime and stime are fields 14 and 15; `fields` starts at field 3.
    Duration::from_millis((ticks(11) + ticks(12)) * 10)
}

fn process_cpu_time() -> Duration {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let fields: Vec<&str> = stat
        .rsplit_once(')')
        .map(|(_, rest)| rest.split_whitespace().collect())
        .unwrap_or_default();
    let ticks = |index: usize| fields.get(index).and_then(|f| f.parse::<u64>().ok()).unwrap_or(0);
    Duration::from_millis((ticks(11) + ticks(12)) * 10)
}

// MESH_IDLE_SECONDS (default 20) sets the measured window.
// cargo test -p mesh-core-shell --release --features gpu --lib live_idle_load -- --ignored --nocapture --test-threads=1
#[test]
#[ignore = "live compositor: runs the Glass profile with its real backends and measures idle work"]
fn live_idle_load() {
    assert!(!cfg!(debug_assertions), "run with --release");
    if !compositor_reachable() {
        eprintln!("skipping live idle load: no reachable compositor on WAYLAND_DISPLAY");
        return;
    }
    let window = Duration::from_secs(
        std::env::var("MESH_IDLE_SECONDS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(20),
    );
    let sandbox = Sandbox::new();
    // MESH_IDLE_PROFILE measures another profile than Glass.
    if let Ok(profile) = std::env::var("MESH_IDLE_PROFILE") {
        std::fs::write(sandbox.0.join("config/active-profile"), profile).unwrap();
    }
    let mut shell = new_live_shell();
    if !shell.presentation_engine.supports_blocking_dispatch() {
        eprintln!("skipping live idle load: the Wayland surface backend did not initialise");
        return;
    }
    shell
        .presentation_engine
        .set_layer_namespace_suffix(REPLAY_NAMESPACE_SUFFIX);
    let started = Instant::now();
    let boot = Duration::from_secs(8);
    let measured = Rc::new(RefCell::new(None::<(Instant, Instant, Duration, Duration, Duration, Duration)>));
    let result = Rc::clone(&measured);
    let mut window_start = None;
    let heap_start = Rc::new(RefCell::new(None::<usize>));
    let window_heap = Rc::clone(&heap_start);
    shell.replay = Some(ReplayHarness {
        suppress_backends: false,
        wake_at: None,
        driver: Box::new(move |shell| {
            let now = Instant::now();
            match window_start {
                None if now - started >= boot => {
                    // MESH_IDLE_UNPROFILED measures the shell as it runs
                    // normally, without per-stage profiling records.
                    if std::env::var_os("MESH_IDLE_UNPROFILED").is_none() {
                        shell.profiling.capture = Some(Vec::new());
                        shell.enqueue_effects(std::iter::once(CoreRequest::ToggleDebugProfiling));
                    }
                    window_start = Some((now, thread_cpu_time(), process_cpu_time()));
                    let heap = malloc_info();
                    *heap_start.borrow_mut() = Some(heap.uordblks + heap.hblkhd);
                    ReplayStep { wake_at: Some(now + window) }
                }
                None => ReplayStep { wake_at: Some(started + boot) },
                Some((from, thread_cpu, process_cpu)) if now - from >= window => {
                    // MESH_IDLE_EXIT ends the process here, so a heap profiler
                    // reports what the idle shell holds as still allocated.
                    if std::env::var_os("MESH_IDLE_EXIT").is_some() {
                        std::process::exit(0);
                    }
                    *result.borrow_mut() = Some((
                        from,
                        now,
                        thread_cpu,
                        thread_cpu_time(),
                        process_cpu,
                        process_cpu_time(),
                    ));
                    shell.enqueue_effects(std::iter::once(CoreRequest::Shutdown));
                    ReplayStep { wake_at: None }
                }
                Some((from, ..)) => ReplayStep { wake_at: Some(from + window) },
            }
        }),
    });
    shell.run().expect("the idle shell must exit cleanly");
    let (from, to, thread_before, thread_after, process_before, process_after) =
        measured.borrow().expect("the idle window never closed");
    let seconds = (to - from).as_secs_f64();
    let per_second = |duration: Duration| duration.as_secs_f64() * 1000.0 / seconds;
    metric("live_idle_shell_thread_cpu_ms_per_s", per_second(thread_after - thread_before));
    metric("live_idle_process_cpu_ms_per_s", per_second(process_after - process_before));
    if let Some(start) = *window_heap.borrow() {
        let heap = malloc_info();
        let end = heap.uordblks + heap.hblkhd;
        metric("live_idle_heap_in_use_mib", end as f64 / 1048576.0);
        metric(
            "live_idle_heap_growth_kib_per_min",
            (end as f64 - start as f64) / 1024.0 / seconds * 60.0,
        );
    }
    // MESH_IDLE_SMAPS lists the largest resident mappings by name.
    if std::env::var_os("MESH_IDLE_SMAPS").is_some() {
        let smaps = std::fs::read_to_string("/proc/self/smaps").unwrap_or_default();
        let mut by_name = BTreeMap::<String, u64>::new();
        let mut name = String::new();
        for line in smaps.lines() {
            if let Some(kib) = line.strip_prefix("Rss:") {
                let kib: u64 = kib.trim().trim_end_matches("kB").trim().parse().unwrap_or(0);
                *by_name.entry(name.clone()).or_default() += kib;
            } else if line.split_whitespace().next().is_some_and(|range| range.contains('-')) {
                name = line.split_whitespace().nth(5).unwrap_or("[anon]").to_string();
            }
        }
        let mut rows: Vec<_> = by_name.into_iter().collect();
        rows.sort_by(|a, b| b.1.cmp(&a.1));
        for (name, kib) in rows.into_iter().take(15) {
            eprintln!("smaps {:>8.1} MiB {name}", kib as f64 / 1024.0);
        }
    }
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    for field in ["VmRSS", "VmHWM", "RssAnon", "RssFile"] {
        if let Some(kib) = status
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{field}:")))
            .and_then(|value| value.trim().trim_end_matches("kB").trim().parse::<f64>().ok())
        {
            metric(&format!("live_idle_{}_mib", field.to_lowercase()), kib / 1024.0);
        }
    }
    let records = shell.profiling.capture.clone().unwrap_or_default();
    let mut totals = BTreeMap::<(String, &str, String), (u32, u64)>::new();
    for record in &records {
        if let CapturedRecord::Stage {
            at,
            surface_id,
            stage,
            micros,
            trigger,
        } = record
            && (from..to).contains(at)
            && !trigger.as_deref().is_some_and(|trigger| trigger.starts_with("attribution:"))
        {
            let entry = totals
                .entry((surface_id.clone(), stage.label(), trigger.clone().unwrap_or_default()))
                .or_default();
            entry.0 += 1;
            entry.1 += micros;
        }
    }
    let mut ranked: Vec<_> = totals.into_iter().collect();
    ranked.sort_by(|a, b| b.1.1.cmp(&a.1.1));
    for ((surface, stage, trigger), (count, micros)) in ranked.iter().take(40) {
        eprintln!(
            "idle {surface} {stage} [{trigger}]: {:.2}/s, {:.3} ms/s",
            *count as f64 / seconds,
            *micros as f64 / 1000.0 / seconds
        );
    }
    for ((surface, stage, _), (count, _)) in &ranked {
        if *stage == "total_surface_render" {
            metric(
                &format!("live_idle_{}_renders_per_s", slug(surface)),
                *count as f64 / seconds,
            );
        }
    }
}

fn rss_mib() -> (f64, f64) {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let field = |name: &str| {
        status
            .lines()
            .find_map(|line| line.strip_prefix(name))
            .and_then(|value| value.trim().trim_end_matches("kB").trim().parse::<f64>().ok())
            .unwrap_or(0.0)
            / 1024.0
    };
    (field("VmRSS:"), field("RssAnon:"))
}

// MESH_CHURN_CYCLES (default 20) sets how many open/close cycles run.
// cargo test -p mesh-core-shell --release --features gpu --lib live_memory_churn -- --ignored --nocapture --test-threads=1
#[test]
#[ignore = "live compositor: opens and closes Glass surfaces repeatedly and reports memory growth"]
fn live_memory_churn() {
    assert!(!cfg!(debug_assertions), "run with --release");
    if !compositor_reachable() {
        eprintln!("skipping live memory churn: no reachable compositor on WAYLAND_DISPLAY");
        return;
    }
    let cycles: u32 = std::env::var("MESH_CHURN_CYCLES")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(20);
    let _sandbox = Sandbox::new();
    let mut shell = new_live_shell();
    if !shell.presentation_engine.supports_blocking_dispatch() {
        eprintln!("skipping live memory churn: the Wayland surface backend did not initialise");
        return;
    }
    shell
        .presentation_engine
        .set_layer_namespace_suffix(REPLAY_NAMESPACE_SUFFIX);
    const SURFACES: [&str; 3] = ["settings", "glass-dashboard", "radial-launcher"];
    let started = Instant::now();
    let samples = Rc::new(RefCell::new(Vec::<(u32, f64, f64)>::new()));
    let recorded = Rc::clone(&samples);
    let mut step = 0u32;
    let mut next = started + Duration::from_secs(6);
    let mut ids = Vec::new();
    shell.replay = Some(ReplayHarness {
        suppress_backends: true,
        wake_at: None,
        driver: Box::new(move |shell| {
            let now = Instant::now();
            if now < next {
                return ReplayStep { wake_at: Some(next) };
            }
            if ids.is_empty() {
                for short in SURFACES {
                    if let Some(runtime) =
                        shell.components.iter().find(|runtime| runtime.surface_id.contains(short))
                    {
                        ids.push(runtime.surface_id.to_string());
                    }
                }
                for (interface, payload) in fixed_service_state() {
                    if let Ok(requests) = shell.broadcast_service_event(service(interface, payload)) {
                        shell.enqueue_effects(requests);
                    }
                }
                let (rss, anon) = rss_mib();
                recorded.borrow_mut().push((0, rss, anon));
            }
            let cycle = step / 2;
            if cycle >= cycles {
                let (rss, anon) = rss_mib();
                recorded.borrow_mut().push((cycle, rss, anon));
                shell.enqueue_effects([CoreRequest::Shutdown]);
                return ReplayStep { wake_at: None };
            }
            let showing = step % 2 == 0;
            for id in &ids {
                shell.enqueue_effects(std::iter::once(if showing {
                    CoreRequest::ShowSurface { surface_id: id.clone() }
                } else {
                    CoreRequest::HideSurface { surface_id: id.clone() }
                }));
            }
            if showing && cycle % 5 == 4 {
                let (rss, anon) = rss_mib();
                recorded.borrow_mut().push((cycle, rss, anon));
            }
            step += 1;
            next = now + Duration::from_millis(if showing { 700 } else { 500 });
            ReplayStep { wake_at: Some(next) }
        }),
    });
    shell.run().expect("the churn shell must exit cleanly");
    for (cycle, rss, anon) in samples.borrow().iter() {
        eprintln!("churn cycle {cycle}: rss {rss:.1} MiB, anon {anon:.1} MiB");
    }
    let samples = samples.borrow();
    if let (Some(first), Some(last)) = (samples.first(), samples.last()) {
        metric("live_churn_rss_growth_mib", last.1 - first.1);
        metric("live_churn_anon_growth_mib", last.2 - first.2);
    }
}

// MESH_SWITCH_PROFILE (default "desk") is the profile alternated with Glass;
// MESH_SWITCH_CYCLES (default 6) round trips run.
// cargo test -p mesh-core-shell --release --features gpu --lib live_profile_switch_memory -- --ignored --nocapture --test-threads=1
#[test]
#[ignore = "live compositor: switches profiles back and forth and reports memory growth"]
fn live_profile_switch_memory() {
    assert!(!cfg!(debug_assertions), "run with --release");
    if !compositor_reachable() {
        eprintln!("skipping live profile switch memory: no reachable compositor on WAYLAND_DISPLAY");
        return;
    }
    let other = std::env::var("MESH_SWITCH_PROFILE").unwrap_or_else(|_| "desk".into());
    assert_ne!(other, "glass", "the comparison profile must differ from Glass");
    let cycles: u32 = std::env::var("MESH_SWITCH_CYCLES")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(6);
    // As `mesh-shell` does before starting; `MESH_SWITCH_ARENAS=default` measures glibc's default.
    if std::env::var("MESH_SWITCH_ARENAS").as_deref() != Ok("default") {
        crate::limit_allocator_arenas();
    }
    let _sandbox = Sandbox::new();
    let mut shell = new_live_shell();
    if !shell.presentation_engine.supports_blocking_dispatch() {
        eprintln!("skipping live profile switch memory: the Wayland surface backend did not initialise");
        return;
    }
    shell
        .presentation_engine
        .set_layer_namespace_suffix(REPLAY_NAMESPACE_SUFFIX);
    let samples = Rc::new(RefCell::new(Vec::<(u32, f64, f64)>::new()));
    let recorded = Rc::clone(&samples);
    let mut step = 0u32;
    let mut next = Instant::now() + Duration::from_secs(6);
    shell.replay = Some(ReplayHarness {
        suppress_backends: true,
        wake_at: None,
        driver: Box::new(move |shell| {
            let now = Instant::now();
            if now < next {
                return ReplayStep { wake_at: Some(next) };
            }
            let expected = if step % 2 == 0 { "glass" } else { other.as_str() };
            if shell.active_profile_id.as_deref() != Some(expected)
                || shell.pending_profile_switch.is_some()
                || shell.profile_handoff.is_some()
            {
                assert!(
                    now.saturating_duration_since(next) < Duration::from_secs(30),
                    "switch step {step} never settled on {expected}, active {:?}",
                    shell.active_profile_id
                );
                return ReplayStep {
                    wake_at: Some(now + Duration::from_millis(100)),
                };
            }
            eprintln!("switch step {step}: active {expected}");
            let cycle = step / 2;
            if step % 2 == 0 {
                let lua = mesh_core_scripting::pool::thread_vm();
                let _ = lua.gc_collect();
                let _ = lua.gc_collect();
                if std::env::var_os("MESH_SWITCH_TRIM").is_some() {
                    unsafe extern "C" {
                        fn malloc_trim(pad: usize) -> i32;
                    }
                    // SAFETY: glibc's malloc_trim only releases free heap pages.
                    unsafe { malloc_trim(0) };
                }
                let (rss, anon) = rss_mib();
                let info = malloc_info();
                if let Some((decoded, prepared)) = mesh_core_render::surface::backdrop_pixel_bytes() {
                    eprintln!(
                        "switch cycle {cycle}: wallpaper source {:.2} MiB, prepared {:.2} MiB",
                        decoded as f64 / 1048576.0,
                        prepared as f64 / 1048576.0,
                    );
                }
                eprintln!(
                    "switch cycle {cycle}: Skia shared resource cache {:.2} MiB",
                    mesh_core_render::surface::skia_resource_cache_bytes() as f64 / 1048576.0,
                );
                eprintln!(
                    "switch cycle {cycle}: luau heap {:.1} MiB, malloc in use {:.1} MiB (+{:.1} MiB mmapped), free in arenas {:.1} MiB",
                    lua.used_memory() as f64 / 1048576.0,
                    info.uordblks as f64 / 1048576.0,
                    info.hblkhd as f64 / 1048576.0,
                    info.fordblks as f64 / 1048576.0,
                );
                recorded.borrow_mut().push((cycle, rss, anon));
            }
            if cycle >= cycles {
                shell.enqueue_effects([CoreRequest::Shutdown]);
                return ReplayStep { wake_at: None };
            }
            let profile_id = if step % 2 == 0 { other.clone() } else { "glass".to_string() };
            shell.enqueue_effects([CoreRequest::SwitchProfile { profile_id }]);
            step += 1;
            next = now + Duration::from_secs(4);
            ReplayStep { wake_at: Some(next) }
        }),
    });
    shell.run().expect("the switching shell must exit cleanly");
    for (cycle, rss, anon) in samples.borrow().iter() {
        eprintln!("switch cycle {cycle}: rss {rss:.1} MiB, anon {anon:.1} MiB");
    }
    let samples = samples.borrow();
    if let (Some(first), Some(last)) = (samples.get(1), samples.last()) {
        metric("live_switch_rss_growth_mib", last.1 - first.1);
        metric("live_switch_anon_growth_mib", last.2 - first.2);
    }
}

// Scrolls the parallax wallpaper picker with the wallpaper service's cached
// panoramas (`~/.cache/mesh/wallpaper-panoramas`, or `PARALLAX_PANORAMAS`):
// three bursts of eight wheel notches 48 ms apart, then a settle.
// cargo test -p mesh-core-shell --release --features gpu --lib live_parallax_scroll_load -- --ignored --nocapture --test-threads=1
#[test]
#[ignore = "live compositor: scrolls the parallax wallpaper picker"]
fn live_parallax_scroll_load() {
    assert!(!cfg!(debug_assertions), "run with --release");
    if !compositor_reachable() {
        eprintln!("skipping live parallax load: no reachable compositor on WAYLAND_DISPLAY");
        return;
    }
    let directory = std::env::var_os("PARALLAX_PANORAMAS")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .map(|home| std::path::PathBuf::from(home).join(".cache/mesh/wallpaper-panoramas"))
        });
    let Some(mut panoramas) = directory.and_then(|dir| std::fs::read_dir(dir).ok()).map(|dir| {
        dir.filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| path.extension().is_some_and(|ext| ext == "jpg" || ext == "png"))
            .collect::<Vec<_>>()
    }) else {
        eprintln!("skipping live parallax load: no panorama cache");
        return;
    };
    panoramas.sort();
    panoramas.truncate(16);
    let wallpapers: Vec<_> = panoramas
        .iter()
        .enumerate()
        .map(|(index, path)| {
            let path = path.display().to_string();
            serde_json::json!({
                "path": path, "name": format!("w{index:02}"), "thumbnail": path,
                "panorama": path, "color": "",
            })
        })
        .collect();
    let _sandbox = Sandbox::new();
    let mut shell = new_live_shell();
    if !shell.presentation_engine.supports_blocking_dispatch() {
        eprintln!("skipping live parallax load: the Wayland surface backend did not initialise");
        return;
    }
    shell
        .presentation_engine
        .set_layer_namespace_suffix(REPLAY_NAMESPACE_SUFFIX);
    let outcome = Rc::new(RefCell::new(Outcome::default()));
    let recorded = Rc::clone(&outcome);
    let started = Instant::now();
    let mut stage = 0u32;
    let mut next = started + Duration::from_secs(5);
    let mut surface = String::new();
    let mut window_started = started;
    shell.replay = Some(ReplayHarness {
        suppress_backends: true,
        wake_at: None,
        driver: Box::new(move |shell| {
            let now = Instant::now();
            if now < next {
                return ReplayStep { wake_at: Some(next) };
            }
            match stage {
                0 => {
                    let Some(id) = shell
                        .components
                        .iter()
                        .find(|runtime| runtime.surface_id.contains("wallpaper-parallax"))
                        .map(|runtime| runtime.surface_id.to_string())
                    else {
                        recorded.borrow_mut().failure = Some("no wallpaper-parallax surface".into());
                        shell.enqueue_effects([CoreRequest::Shutdown]);
                        return ReplayStep { wake_at: None };
                    };
                    surface = id;
                    {
                        let mut outcome = recorded.borrow_mut();
                        outcome.gpu = shell.presentation_engine.gpu_canvas_available();
                        outcome.surfaces.insert("parallax", surface.clone());
                    }
                    let payload = serde_json::json!({
                        "available": true, "directory": "/walls", "wallpapers": wallpapers,
                    });
                    if let Ok(requests) =
                        shell.broadcast_service_event(service("mesh.wallpapers", payload))
                    {
                        shell.enqueue_effects(requests);
                    }
                    shell.enqueue_effects([CoreRequest::ShowSurface {
                        surface_id: surface.clone(),
                    }]);
                    shell.profiling.capture = Some(Vec::new());
                    shell.enqueue_effects(std::iter::once(CoreRequest::ToggleDebugProfiling));
                    stage = 1;
                    next = now + Duration::from_secs(3);
                }
                1..=24 => {
                    if stage == 1 {
                        window_started = now;
                    }
                    let center = shell
                        .components
                        .iter()
                        .find(|runtime| *runtime.surface_id == *surface)
                        .and_then(|runtime| runtime.component.last_widget_tree())
                        .map(|tree| (tree.layout.width / 2.0, tree.layout.height / 2.0))
                        .unwrap_or((400.0, 300.0));
                    shell.pending_wayland_events.push_back(WindowEvent::PointerMove {
                        surface_id: surface.as_str().into(),
                        x: center.0,
                        y: center.1,
                    });
                    shell.pending_wayland_events.push_back(WindowEvent::Scroll {
                        surface_id: surface.as_str().into(),
                        x: center.0,
                        y: center.1,
                        dx: 0.0,
                        dy: if stage <= 16 { -1.0 } else { 1.0 },
                    });
                    stage += 1;
                    // Bursts of eight notches, 48 ms apart, a second between bursts.
                    next = now
                        + if (stage - 1) % 8 == 0 {
                            Duration::from_millis(1000)
                        } else {
                            Duration::from_millis(48)
                        };
                }
                _ => {
                    recorded
                        .borrow_mut()
                        .windows
                        .push(("parallax_scroll", window_started, now));
                    shell.enqueue_effects([
                        CoreRequest::HideSurface {
                            surface_id: surface.clone(),
                        },
                        CoreRequest::Shutdown,
                    ]);
                    return ReplayStep { wake_at: None };
                }
            }
            ReplayStep { wake_at: Some(next.max(now + Duration::from_millis(1))) }
        }),
    });
    shell.run().expect("the parallax shell must exit cleanly");
    let outcome = outcome.borrow();
    if let Some(failure) = &outcome.failure {
        panic!("live parallax load failed: {failure}");
    }
    eprintln!("raster path: {}", shell.presentation_engine.render_path());
    let records = shell.profiling.capture.clone().unwrap_or_default();
    let surface = outcome.surfaces["parallax"].clone();
    for (name, from, to) in &outcome.windows {
        eprintln!("window {name}: {from:?} .. {to:?}");
        report_window(&records, name, *from, *to);
        presented_cadence(&records, name, &surface, *from, *to, outcome.gpu);
    }
}

#[repr(C)]
#[derive(Default)]
struct MallInfo2 {
    arena: usize,
    ordblks: usize,
    smblks: usize,
    hblks: usize,
    hblkhd: usize,
    usmblks: usize,
    fsmblks: usize,
    uordblks: usize,
    fordblks: usize,
    keepcost: usize,
}

/// glibc's allocator statistics: bytes in use (`uordblks`), in direct mmaps
/// (`hblkhd`) and free inside its arenas (`fordblks`).
fn malloc_info() -> MallInfo2 {
    unsafe extern "C" {
        fn mallinfo2() -> MallInfo2;
    }
    // SAFETY: mallinfo2 only reads allocator statistics.
    unsafe { mallinfo2() }
}

/// Compare first presentation with and without idle layer preparation under
/// identical service data. Run each mode in a fresh process for RSS isolation.
#[test]
#[ignore = "live compositor: opens hidden Glass layers in sequence"]
fn live_layer_first_open() {
    assert!(!cfg!(debug_assertions), "run with --release");
    assert!(compositor_reachable());
    let _sandbox = Sandbox::new();
    let mut shell = new_live_shell();
    assert!(shell.presentation_engine.supports_blocking_dispatch());
    shell
        .presentation_engine
        .set_layer_namespace_suffix(REPLAY_NAMESPACE_SUFFIX);
    let mut initialized = false;
    let mut next = Instant::now() + BOOT_MIN;
    let mut layers = Vec::new();
    let mut opening: Option<(String, Instant)> = None;
    let mut closing = None;
    let mut measured = false;
    let cold = std::env::var_os("MESH_COLD_LAYERS").is_some();
    shell.replay = Some(ReplayHarness {
        suppress_backends: true,
        wake_at: None,
        driver: Box::new(move |shell| {
            let now = Instant::now();
            if !initialized {
                for (interface, payload) in fixed_service_state() {
                    let requests = shell
                        .broadcast_service_event(service(interface, payload))
                        .unwrap();
                    shell.enqueue_effects(requests);
                }
                for runtime in &mut shell.components {
                    runtime.prewarmed = cold;
                }
                initialized = true;
            }
            if now < next {
                return ReplayStep {
                    wake_at: Some(next),
                };
            }
            if !measured {
                let heap = malloc_info();
                metric(
                    "layer_idle_heap_mib",
                    (heap.uordblks + heap.hblkhd) as f64 / 1048576.0,
                );
                metric("layer_idle_rss_mib", rss_mib().0);
                for runtime in &shell.components {
                    if shell
                        .surfaces
                        .get(&runtime.surface_id)
                        .is_some_and(|surface| {
                            surface.role == mesh_core_wayland::SurfaceRole::Layer
                                && !shell.surface_is_effectively_visible(&runtime.surface_id)
                        })
                        && runtime.parent.popup_config.is_none()
                        && !runtime.quarantined
                    {
                        eprintln!("layer {} warmed={}", runtime.surface_id, runtime.painted);
                        layers.push(runtime.surface_id.to_string());
                    }
                }
                assert!(!layers.is_empty());
                shell.profiling.capture = Some(Vec::new());
                shell.enqueue_effects([CoreRequest::ToggleDebugProfiling]);
                measured = true;
                next = now + GAP;
            } else if let Some((id, from)) = opening.take() {
                let records = shell.profiling.capture.as_deref().unwrap();
                let gpu = shell.presentation_engine.gpu_canvas_available();
                if let Some(presented) = first_present_after(records, &id, from, gpu) {
                    metric(
                        &format!("{}_first_ms", slug(&id)),
                        (presented - from).as_secs_f64() * 1000.0,
                    );
                    let frames = frames_in(records, &id, from, now);
                    if let Some(ms) = frames.render_ms.first() {
                        metric(&format!("{}_render_ms", slug(&id)), *ms);
                    }
                    closing = Some(id);
                    next = now + GAP;
                } else {
                    assert!(now - from < OPEN_LIMIT, "{id} did not present");
                    opening = Some((id, from));
                    next = now + INPUT_INTERVAL;
                }
            } else if let Some(surface_id) = closing.take() {
                shell.enqueue_effects([CoreRequest::HideSurface { surface_id }]);
                next = now + GAP;
            } else if let Some(surface_id) = layers.pop() {
                opening = Some((surface_id.clone(), now));
                shell.enqueue_effects([CoreRequest::ShowSurface { surface_id }]);
                next = now + INPUT_INTERVAL;
            } else {
                shell.enqueue_effects([CoreRequest::Shutdown]);
                return ReplayStep { wake_at: None };
            }
            ReplayStep {
                wake_at: Some(next),
            }
        }),
    });
    shell.run().unwrap();
    eprintln!("raster path: {}", shell.presentation_engine.render_path());
}

use super::query::{self, ElementQuery, ElementSnapshot};
use super::stand_ins::{RecordedServiceCall, ServiceStandIns};
use crate::shell::{CoreEvent, ServiceEvent, Shell, ShellRunError, SourcedRequest};
use mesh_core_scripting::clock::ManualClock;
use mesh_core_surface_policy::SafeAreaInsets;
use mesh_core_surface_policy::outputs::OutputGeometry;
use mesh_core_wayland::{Edge, SurfaceRole};
use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

/// A frame of held time, so transitions and keyframes are sampled the way a
/// 60 Hz output samples them.
pub(super) const FRAME: Duration = Duration::from_millis(16);
/// More frames than this in one `advance` are spread evenly instead.
const MAX_FRAMES_PER_ADVANCE: u32 = 240;
const DURABLE_WRITE_TIMEOUT: Duration = Duration::from_secs(5);
/// Renders a settle may take before giving up on a component that keeps
/// asking for another frame (an endless animation).
pub(super) const MAX_SETTLE_RENDERS: usize = 8;

#[derive(Debug, thiserror::Error)]
pub enum HarnessError {
    #[error("{0}")]
    Setup(String),
    #[error("shell: {0}")]
    Shell(#[from] ShellRunError),
    #[error("component: {0}")]
    Component(#[from] mesh_core_frontend_shell_adapter::ComponentError),
    #[error("no element matches {0}")]
    NoElement(String),
}

/// How to mount the module under test.
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MountOptions {
    /// Component props, as the module's `props.global` setting.
    #[serde(default)]
    pub props: serde_json::Map<String, serde_json::Value>,
    /// Initial stand-in state per interface, merged over contract defaults.
    #[serde(default)]
    pub services: BTreeMap<String, serde_json::Map<String, serde_json::Value>>,
    /// The entrypoint to mount; the module's `main` when absent.
    pub entrypoint: Option<String>,
    /// An alternative UI root relative to the installed module's `tests/` directory.
    pub fixture: Option<String>,
    /// Shell settings for the private profile (`shell.theme`, `shell.i18n`, …).
    #[serde(default)]
    pub settings: serde_json::Map<String, serde_json::Value>,
    /// Theme module for the private profile; the shell's built-in theme when
    /// absent.
    pub theme: Option<String>,
    /// Icon pack chain; the module's own `mesh.uses.resources.icons` when
    /// absent.
    pub icons: Option<Vec<String>>,
    /// Logical size of the output the surface is on, which `@container`
    /// queries without a sized container ancestor resolve against;
    /// [`DEFAULT_OUTPUT`] when absent.
    pub output: Option<OutputSize>,
    /// The compositor's preferred scale for the surface (0.5 to 4); 1 when
    /// absent. Screenshots are `scale` times the logical size.
    pub scale: Option<f32>,
    /// Logical width the compositor answers the surface's configure with. A
    /// surface that spans its output's width (left and right anchors) lays
    /// out at it, so `@container (max-width)` rules apply; a fit-content
    /// surface ignores it.
    pub width: Option<u32>,
    /// The connector of the output the surface is on, which scripts read as
    /// `surface.output`; [`DEFAULT_CONNECTOR`] when absent.
    pub connector: Option<String>,
    /// Space other surfaces reserve on the output, in logical pixels per
    /// edge. The mounted surface's own exclusive zone adds to it in
    /// `surface.safe_area`, and `surface.work_area` is what is left.
    pub safe_area: Option<SafeAreaOptions>,
}

/// Optional per-edge safe-area insets for [`MountOptions`]; omitted edges default to 0.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SafeAreaOptions {
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
    pub left: u32,
}

/// A child surface of the mounted component.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct PopupInfo {
    /// The id elements inside it carry as `surface`.
    pub surface: String,
    /// Runtime key of the node it realizes.
    pub node_key: String,
    /// `popover`, `tooltip`, `window`, ...
    pub kind: String,
    /// Playing its exit transition.
    pub closing: bool,
}

/// What a pointer does where [`ComponentHarness::pointer`] moves it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PointerAction {
    /// Only move there (hover).
    Move,
    /// Press and release the primary button.
    Click,
    /// Turn the wheel: positive `dy` scrolls up, positive `dx` right.
    Scroll { dx: f32, dy: f32 },
}

/// Linux `BTN_LEFT`, the primary button code Wayland reports.
const BTN_LEFT: u32 = 0x110;

/// An output's logical size in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
pub struct OutputSize {
    pub width: u32,
    pub height: u32,
}

/// The output a mounted surface is on unless a test names another.
pub const DEFAULT_OUTPUT: OutputSize = OutputSize {
    width: 1920,
    height: 1080,
};
/// The connector of a mounted surface's output unless a test names another.
pub const DEFAULT_CONNECTOR: &str = "TEST-1";
pub(super) const TEST_OUTPUT_ID: u32 = 1;

/// One module mounted in a private headless shell; see the module docs.
pub struct ComponentHarness {
    pub(super) shell: Shell,
    clock: ManualClock,
    pub(super) surface_id: String,
    module_id: String,
    states: BTreeMap<String, serde_json::Map<String, serde_json::Value>>,
    /// Recorded calls already considered for optimistic `stateBinding`s.
    bound_calls: usize,
    /// The output space a surface that spans the output's height lays out in;
    /// `None` when the test answers the configure itself (`width`).
    output_area: Option<OutputArea>,
    /// The size last granted to such a surface.
    granted: Option<(u32, u32)>,
    source: MountSource,
    _env: EnvOverride,
    _dir: tempfile::TempDir,
}

/// What a mount was built from, for [`ComponentHarness::remount`].
#[derive(Debug)]
struct MountSource {
    graph_path: PathBuf,
    module_dir: PathBuf,
    options: MountOptions,
}

#[derive(Debug, Clone, Copy)]
struct OutputArea {
    size: OutputSize,
    reserved: SafeAreaOptions,
}

impl ComponentHarness {
    /// Mount `module_id` from the root graph at `graph_path`. The graph is
    /// read, never written: the shell runs over a private copy whose modules
    /// directory points at the original one.
    pub fn mount(
        graph_path: &Path,
        module_dir: &Path,
        module_id: &str,
        options: &MountOptions,
    ) -> Result<Self, HarnessError> {
        let dir = tempfile::Builder::new()
            .prefix("mesh-test-")
            .tempdir()
            .map_err(|error| HarnessError::Setup(format!("temporary directory: {error}")))?;
        Self::mount_in(
            dir,
            ManualClock::hold(),
            graph_path,
            module_dir,
            module_id,
            options,
        )
    }

    /// Unmount the component and mount it again in a new shell that keeps the
    /// scoped storage and held time, as a shell restart does. Service state,
    /// recorded calls and settings start over from `options`, or from the
    /// options of the last mount.
    pub fn remount(self, options: Option<MountOptions>) -> Result<Self, HarnessError> {
        let Self {
            mut shell,
            clock,
            module_id,
            source,
            _env: env,
            _dir: dir,
            ..
        } = self;
        shell.unmount_components();
        drop(shell);
        drop(env);
        let options = options.unwrap_or(source.options);
        Self::mount_in(
            dir,
            clock,
            &source.graph_path,
            &source.module_dir,
            &module_id,
            &options,
        )
    }

    fn mount_in(
        dir: tempfile::TempDir,
        clock: ManualClock,
        graph_path: &Path,
        module_dir: &Path,
        module_id: &str,
        options: &MountOptions,
    ) -> Result<Self, HarnessError> {
        let config = dir.path().join("config");
        let private = write_private_config(graph_path, module_dir, &config, module_id, options)?;
        let module_dir = private.as_deref().unwrap_or(module_dir);
        let env = EnvOverride::set(&[
            (
                "MESH_MODULE_GRAPH_PATH",
                config.join("module.json").into_os_string(),
            ),
            (
                "MESH_SETTINGS_PATH",
                config.join("settings.json").into_os_string(),
            ),
            ("MESH_HOME", dir.path().join("home").into_os_string()),
            ("XDG_STATE_HOME", dir.path().join("state").into_os_string()),
            ("MESH_BACKEND", "testing".into()),
        ]);
        let mut shell = Shell::new();
        shell.service_stand_ins = Some(ServiceStandIns::default());
        shell.discover_modules();
        if let Some(reason) = shell.composition_mode.recovery_reason() {
            return Err(HarnessError::Setup(format!(
                "the private profile for {module_id} did not resolve: {reason}"
            )));
        }
        if !shell.modules.contains_key(module_id) {
            return Err(HarnessError::Setup(format!(
                "{module_id} is not in the module graph at {}; install it or run from the checkout that holds it",
                graph_path.display()
            )));
        }
        if let Some(graph) = shell.installed_module_graph.as_ref() {
            let installed = graph
                .module(module_id)
                .and_then(|node| node.manifest_path.parent()?.canonicalize().ok());
            let tested = module_dir.canonicalize().ok();
            // A directory with only tests runs against the installed module.
            let has_sources = module_dir.join("module.json").is_file();
            if has_sources && installed.is_some() && installed != tested {
                return Err(HarnessError::Setup(format!(
                    "{} is a copy of {module_id}, but the graph at {} installs it from {}; \
                     its sources would not be the ones tested. Point MESH_MODULE_GRAPH_PATH at \
                     the graph that installs this directory",
                    module_dir.display(),
                    graph_path.display(),
                    installed.as_deref().unwrap_or(module_dir).display(),
                )));
            }
            let prepared =
                crate::shell::surface_layout::prepare_theme_state_for_graph(&shell.settings, graph)
                    .map_err(|error| HarnessError::Setup(format!("theme: {error}")))?;
            shell.install_prepared_theme(prepared);
        }
        shell.resolve_modules()?;
        if let Some(fixture) = options.fixture.as_deref() {
            if options.entrypoint.is_some() {
                return Err(HarnessError::Setup(
                    "choose either fixture or entrypoint".into(),
                ));
            }
            let module = shell
                .modules
                .get_mut(module_id)
                .ok_or_else(|| HarnessError::Setup(format!("missing fixture owner {module_id}")))?;
            let manifest = std::sync::Arc::make_mut(&mut module.manifest);
            if !manifest
                .entrypoints
                .main
                .as_deref()
                .is_some_and(|entry| entry.ends_with(".mesh"))
            {
                return Err(HarnessError::Setup("fixtures require a UI module".into()));
            }
            // Only the private shell's compile target changes. Graph identity,
            // dependencies, exports and grants still belong to the tested module.
            manifest.entrypoints.main = Some(fixture_entry(&module.path, fixture)?);
        }
        shell.load_frontend_components()?;
        let surface_id = format!("{module_id}#test");
        if !shell
            .components
            .iter()
            .any(|runtime| runtime.surface_id == surface_id)
        {
            return Err(HarnessError::Setup(format!(
                "{module_id} did not mount: {}",
                module_failures(&shell, module_id)
            )));
        }
        let mut requests = shell.mount_components()?;
        requests.extend(shell.sync_theme_service_state()?);
        requests.extend(shell.mark_components_locale_changed()?);
        requests.extend(shell.sync_locale_service_state()?);
        requests.extend(shell.broadcast_core_event(CoreEvent::Started)?);
        shell.drain_requests(&mut requests)?;
        let output = options.output.unwrap_or(DEFAULT_OUTPUT);
        let connector = options.connector.as_deref().unwrap_or(DEFAULT_CONNECTOR);
        let reserved = options.safe_area.unwrap_or_default();
        shell
            .presentation_engine
            .testing_set_outputs(vec![OutputGeometry::new(
                connector,
                0,
                0,
                output.width,
                output.height,
            )]);
        shell.output_placement.set_foreign_reserve(
            connector,
            SafeAreaInsets {
                top: reserved.top,
                right: reserved.right,
                bottom: reserved.bottom,
                left: reserved.left,
            },
        );
        let mut placed = shell.reconcile_output_placement();
        shell.drain_requests(&mut placed)?;
        let mut harness = Self {
            shell,
            clock,
            surface_id,
            module_id: module_id.to_string(),
            states: BTreeMap::new(),
            bound_calls: 0,
            output_area: (options.width.is_none() && !is_embedded_contribution(module_dir))
                .then_some(OutputArea {
                    size: output,
                    reserved,
                }),
            granted: None,
            source: MountSource {
                graph_path: graph_path.to_path_buf(),
                module_dir: module_dir.to_path_buf(),
                options: options.clone(),
            },
            _env: env,
            _dir: dir,
        };
        harness
            .shell
            .presentation_engine
            .testing_set_output_logical_size(TEST_OUTPUT_ID, (output.width, output.height));
        if let Some(width) = options.width {
            harness
                .shell
                .presentation_engine
                .testing_answer_configures_with(&harness.surface_id, (width, output.height));
        }
        for (interface, state) in &options.services {
            harness.set_service_state(interface, state.clone())?;
        }
        let mut shown = harness
            .shell
            .set_surface_visibility_now(harness.surface_id.clone(), true)?;
        harness.shell.drain_requests(&mut shown)?;
        harness.settle()?;
        harness
            .shell
            .presentation_engine
            .testing_set_surface_output(&harness.surface_id, TEST_OUTPUT_ID, true);
        harness.settle()?;
        if let Some(scale) = options.scale {
            if !harness
                .shell
                .presentation_engine
                .testing_set_surface_scale(&harness.surface_id, scale)
            {
                return Err(HarnessError::Setup(format!("cannot set scale {scale}")));
            }
            harness.settle()?;
        }
        Ok(harness)
    }

    pub(in crate::shell) fn accessibility_parts(&mut self) -> (&mut Shell, &ManualClock, &str) {
        (&mut self.shell, &self.clock, &self.surface_id)
    }

    pub fn module_id(&self) -> &str {
        &self.module_id
    }

    /// The contract's default state with `available` set: a stand-in starts
    /// from a complete snapshot, as a real provider's first one is, so tests
    /// write only the fields they exercise.
    fn contract_default_state(&self, interface: &str) -> serde_json::Map<String, serde_json::Value> {
        let mut state = serde_json::Map::new();
        if let Some(contract) = self.shell.interfaces.resolve(interface, None).contract {
            for field in &contract.state_fields {
                if let Some(default) = &field.default {
                    state.insert(field.name.clone(), default.clone());
                }
            }
        }
        state.insert("available".to_string(), serde_json::Value::Bool(true));
        state
    }

    /// Merge `state` into the stand-in state of `interface` and deliver it
    /// as the provider's next snapshot. A `null` field is removed.
    pub fn set_service_state(
        &mut self,
        interface: &str,
        state: serde_json::Map<String, serde_json::Value>,
    ) -> Result<(), HarnessError> {
        let interface = mesh_core_service::canonical_interface_name(interface);
        let defaults = if self
            .shell
            .builtin_interface_catalog
            .resolve(&interface, None)
            .contract
            .is_some()
        {
            self.stand_ins().seeded.insert(interface.clone());
            self.shell
                .latest_service_state
                .get(&interface)
                .and_then(|event| event.state.as_object())
                .cloned()
                .unwrap_or_default()
        } else {
            self.contract_default_state(&interface)
        };
        let merged = self.states.entry(interface.clone()).or_insert(defaults);
        for (field, value) in state {
            if value.is_null() {
                merged.remove(&field);
            } else {
                merged.insert(field, value);
            }
        }
        let event = ServiceEvent::Updated {
            service: interface,
            source_module: "@mesh/test-stand-in".into(),
            payload: serde_json::Value::Object(merged.clone()),
        };
        self.shell.record_shell_service_state(&event);
        let mut requests = self.shell.deliver_service_event(&event)?;
        self.shell.drain_requests(&mut requests)?;
        self.settle()
    }

    /// Apply the `stateBinding` of every completed call not yet considered,
    /// as the shell's optimistic state path does for a real provider: the
    /// bound field takes the call's argument (or toggles) and is delivered
    /// as the stand-in's next snapshot.
    fn apply_optimistic_bindings(&mut self) -> Result<(), HarnessError> {
        let calls = self.calls();
        let fresh = calls[self.bound_calls.min(calls.len())..].to_vec();
        self.bound_calls = calls.len();
        for call in fresh {
            if call.status != "completed" {
                continue;
            }
            let Some(binding) = self
                .shell
                .interfaces
                .resolve(&call.interface, None)
                .contract
                .and_then(|contract| {
                    contract
                        .methods
                        .iter()
                        .find(|method| method.name == call.method)
                        .and_then(|method| method.state_binding.clone())
                })
            else {
                continue;
            };
            let value = match &binding.from_arg {
                Some(arg) => call.payload.get(arg).cloned(),
                None if binding.toggle => {
                    let current = self
                        .states
                        .get(&call.interface)
                        .and_then(|state| state.get(&binding.field))
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false);
                    Some(serde_json::Value::Bool(!current))
                }
                None => None,
            };
            if let Some(value) = value {
                let mut state = serde_json::Map::new();
                state.insert(binding.field, value);
                self.set_service_state(&call.interface, state)?;
            }
        }
        Ok(())
    }

    /// Deliver an interface event, as a provider's `emit` would.
    pub fn emit(
        &mut self,
        interface: &str,
        event: &str,
        payload: serde_json::Value,
    ) -> Result<(), HarnessError> {
        let event = ServiceEvent::InterfaceEvent {
            service: mesh_core_service::canonical_interface_name(interface),
            name: event.to_string(),
            source_module: "@mesh/test-stand-in".into(),
            payload,
        };
        let mut requests = self.shell.deliver_service_event(&event)?;
        self.shell.drain_requests(&mut requests)?;
        self.settle()
    }

    /// Answer later calls of `interface.method` with `result`.
    pub fn set_reply(&mut self, interface: &str, method: &str, result: serde_json::Value) {
        self.stand_ins().set_reply(interface, method, result);
    }

    /// Every service call the component made, in order.
    pub fn calls(&mut self) -> Vec<RecordedServiceCall> {
        self.stand_ins().calls().to_vec()
    }

    /// Every show, hide or toggle surface request the shell applied, in order.
    pub fn surface_requests(&mut self) -> Vec<super::stand_ins::RecordedSurfaceRequest> {
        self.stand_ins().surface_requests().to_vec()
    }

    /// Request a normal show or hide of the mounted surface, retaining the
    /// component, its services and clock. Advance time to finish transitions.
    pub fn set_visible(&mut self, visible: bool) -> Result<(), HarnessError> {
        let mut requests = self
            .shell
            .set_surface_visibility(self.surface_id.clone(), visible)?;
        self.shell.drain_requests(&mut requests)?;
        self.settle()
    }

    fn stand_ins(&mut self) -> &mut ServiceStandIns {
        self.shell
            .service_stand_ins
            .as_mut()
            .expect("a harness shell always has stand-ins")
    }

    /// Move held time forward by `by`, a frame at a time, running due tasks
    /// and rendering each frame.
    pub fn advance(&mut self, by: Duration) -> Result<(), HarnessError> {
        let frames = (by.as_millis() / FRAME.as_millis()).max(1) as u32;
        let frames = frames.min(MAX_FRAMES_PER_ADVANCE);
        // Each frame ends at an exact fraction of `by`, so truncating
        // nanoseconds per step never leaves the last deadline unreached.
        let total = by.as_nanos();
        let mut reached = 0u128;
        for frame in 1..=u128::from(frames) {
            let end = total * frame / u128::from(frames);
            self.clock
                .advance(Duration::from_nanos((end - reached) as u64));
            reached = end;
            self.frame()?;
        }
        self.settle_real_time_work()
    }

    /// Wait for what the shell does in real time, which the test clock does
    /// not pass: settings writes on a worker and the rate-limited refresh of
    /// `mesh.keybinds`. Results would otherwise depend on the machine's speed.
    fn settle_real_time_work(&mut self) -> Result<(), HarnessError> {
        let deadline = Instant::now() + DURABLE_WRITE_TIMEOUT;
        while self.shell.durable_write_pending() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
            self.frame()?;
        }
        if let Some(refresh) = self.shell.keybind_refresh_deadline() {
            std::thread::sleep(refresh.saturating_duration_since(Instant::now()));
            self.frame()?;
        }
        Ok(())
    }

    fn frame(&mut self) -> Result<(), HarnessError> {
        let mut ticked = self.shell.tick_components()?;
        ticked.extend(self.shell.complete_due_surface_transitions()?);
        self.shell.drain_requests(&mut ticked)?;
        self.shell.render_components()?;
        if self.grant_output_height() {
            self.shell.render_components()?;
        }
        let mut paint = self.take_paint_requests();
        self.shell.drain_requests(&mut paint)?;
        Ok(())
    }

    /// Answer the configure of a surface that leaves its height to the
    /// compositor (a full-output root, a side rail) with the output space it
    /// spans. Returns whether the size changed, which needs another render.
    fn grant_output_height(&mut self) -> bool {
        let Some(OutputArea { size, reserved }) = self.output_area else {
            return false;
        };
        let Some(surface) = self.shell.surfaces.get(&self.surface_id) else {
            return false;
        };
        let side_rail = matches!(surface.edge, Some(Edge::Left | Edge::Right))
            && surface.exclusive_zone > 0
            && surface.width > 0;
        let spans_height = surface.role == SurfaceRole::Layer
            && surface.height == 0
            && (side_rail || self.component().component.fills_output());
        if !spans_height {
            return false;
        }
        // A negative zone (`exclusive-zone: ignore`) extends under the space
        // other surfaces reserve.
        let reserved = if surface.exclusive_zone < 0 {
            SafeAreaOptions::default()
        } else {
            reserved
        };
        let span = |extent: u32, reserved: [u32; 2], margins: [i32; 2]| {
            let taken = i64::from(reserved[0])
                + i64::from(reserved[1])
                + i64::from(margins[0])
                + i64::from(margins[1]);
            (i64::from(extent) - taken).clamp(1, i64::from(u32::MAX)) as u32
        };
        let granted = (
            if surface.width > 0 {
                surface.width
            } else {
                span(
                    size.width,
                    [reserved.left, reserved.right],
                    [surface.margin_left, surface.margin_right],
                )
            },
            span(
                size.height,
                [reserved.top, reserved.bottom],
                [surface.margin_top, surface.margin_bottom],
            ),
        );
        if self.granted == Some(granted) {
            return false;
        }
        self.granted = Some(granted);
        let presentation = &mut self.shell.presentation_engine;
        presentation.testing_answer_configures_with(&self.surface_id, granted);
        presentation.testing_set_compositor_size(&self.surface_id, granted);
        true
    }

    /// Render until a frame paints nothing, so a test reads the state its
    /// last action produced.
    pub(super) fn settle(&mut self) -> Result<(), HarnessError> {
        self.apply_optimistic_bindings()?;
        for _ in 0..MAX_SETTLE_RENDERS {
            self.shell.render_components()?;
            let resized = self.grant_output_height();
            let mut paint = self.take_paint_requests();
            let idle = paint.is_empty() && !resized;
            self.shell.drain_requests(&mut paint)?;
            // With time held, a render that paints nothing leaves only work
            // that waits for time (a running transition or animation);
            // rendering again at the same instant cannot advance it.
            if idle {
                break;
            }
        }
        Ok(())
    }

    fn take_paint_requests(&mut self) -> VecDeque<SourcedRequest> {
        let mut requests = VecDeque::new();
        for runtime in &mut self.shell.components {
            let origin = runtime.effect_origin();
            requests.extend(origin.attribute(runtime.component.take_paint_requests()));
        }
        requests
    }

    fn component(&self) -> &crate::shell::ComponentRuntime {
        self.shell
            .components
            .iter()
            .find(|runtime| runtime.surface_id == self.surface_id)
            .expect("the mounted root stays registered")
    }

    /// The child surfaces the component currently has, in creation order.
    pub fn popups(&self) -> Vec<PopupInfo> {
        self.component()
            .children
            .iter()
            .map(|child| PopupInfo {
                surface: child.target.surface_id.to_string(),
                node_key: child.node_key.clone(),
                kind: format!("{:?}", child.kind).to_lowercase(),
                closing: child.closing_until.is_some(),
            })
            .collect()
    }

    /// Each child surface's subtree in the surface's own coordinates, the
    /// space its pointer input and screenshot use.
    fn popup_trees(&self) -> Vec<(String, String, mesh_core_elements::WidgetNode)> {
        let runtime = self.component();
        runtime
            .children
            .iter()
            .filter_map(|child| {
                let padding = (
                    child.content_padding.0 as f32,
                    child.content_padding.1 as f32,
                );
                let mut tree = runtime
                    .component
                    .child_surface_debug_tree(&child.node_key, padding)?;
                // The parent's copy is projected as hidden (names empty,
                // everything invisible); the child surface exists because it
                // is shown, so project the subtree again as its own root.
                mesh_core_elements::normalize_accessibility_with_validated_structure(&mut tree);
                Some((child.target.surface_id.to_string(), child.node_key.clone(), tree))
            })
            .collect()
    }

    /// The mounted tree with each child surface's subtree standing in for
    /// the parent's copy of it (which is projected hidden), so document
    /// order is the authored one. Returns the tree and each child's
    /// `(surface id, node key)`; a child's elements keep its own coordinates.
    fn composed_tree(&self) -> Option<(mesh_core_elements::WidgetNode, Vec<(String, String)>)> {
        let mut tree = self.component().component.last_widget_tree()?.clone();
        let mut children = Vec::new();
        for (surface, key, popup) in self.popup_trees() {
            if replace_subtree(&mut tree, &key, popup) {
                children.push((surface, key));
            }
        }
        Some((tree, children))
    }

    /// Every displayed text of the mounted surface and its open child
    /// surfaces (popovers, tooltips), in document order.
    pub fn text(&self) -> Vec<String> {
        self.composed_tree()
            .map(|(tree, _)| query::visible_text(&tree))
            .unwrap_or_default()
    }

    /// The elements `query` matches, in document order. Elements inside a
    /// child surface carry its id in `surface` and a `rect` in that
    /// surface's coordinates.
    pub fn query_all(&self, query: &ElementQuery) -> Vec<ElementSnapshot> {
        let Some((tree, children)) = self.composed_tree() else {
            return Vec::new();
        };
        let mut found = query::query_all(&tree, query);
        for element in &mut found {
            element.surface = children
                .iter()
                .find(|(_, key)| within_subtree(&element.key, key))
                .map(|(surface, _)| surface.clone());
        }
        found
    }

    /// Apply an element action (`click`, `focus`, `blur`, `set_value`,
    /// `scroll_into_view`, `scroll_to`) to the element with `key`, then
    /// settle.
    pub fn act(
        &mut self,
        key: &str,
        action: &str,
        args: serde_json::Value,
    ) -> Result<(), HarnessError> {
        let surface_id = self.surface_id.clone();
        let runtime = self
            .shell
            .components
            .iter_mut()
            .find(|runtime| runtime.surface_id == surface_id)
            .expect("the mounted root stays registered");
        let origin = runtime.effect_origin();
        let requests = runtime
            .component
            .apply_element_action(key, action, args)
            .ok_or_else(|| HarnessError::NoElement(format!("key {key}")))??;
        let mut requests: VecDeque<SourcedRequest> = origin.attribute(requests).collect();
        self.shell.drain_requests(&mut requests)?;
        self.settle()
    }

    /// Activate an element as a click on it does: its activation handlers, or
    /// the toggle of a native `<switch>` or `<checkbox>`, which also takes the
    /// focus.
    pub fn click(&mut self, key: &str) -> Result<(), HarnessError> {
        let toggles = self
            .component()
            .component
            .last_widget_tree()
            .and_then(|tree| mesh_core_interaction::find_node_by_key(tree, key))
            .is_some_and(|node| {
                mesh_core_interaction::node_is_source(node, &["switch", "checkbox"])
            });
        if toggles {
            self.act(key, "focus", serde_json::json!([]))?;
        }
        self.act(key, "click", serde_json::json!([]))
    }

    /// Deliver a pointer event at surface coordinates (logical pixels, the
    /// space element `rect`s use), as the compositor would, then settle.
    pub fn pointer(&mut self, x: f32, y: f32, action: PointerAction) -> Result<(), HarnessError> {
        self.pointer_on(None, x, y, action)
    }

    /// [`Self::pointer`] on the child surface `surface` (an element's
    /// `surface`), whose coordinates are its own; the mounted surface when
    /// `None`.
    pub fn pointer_on(
        &mut self,
        surface: Option<&str>,
        x: f32,
        y: f32,
        action: PointerAction,
    ) -> Result<(), HarnessError> {
        use mesh_core_presentation::WindowEvent;
        let surface = self.resolve_surface(surface)?;
        let surface_id: std::sync::Arc<str> = std::sync::Arc::from(surface.as_str());
        let events = &mut self.shell.pending_wayland_events;
        events.push_back(WindowEvent::PointerMove {
            surface_id: surface_id.clone(),
            x,
            y,
        });
        match action {
            PointerAction::Move => {}
            PointerAction::Click => {
                // A pointer arrives before it presses: the press acts on the
                // hover path the move produced once a frame has run.
                self.shell.dispatch_wayland()?;
                self.shell.process_effects();
                self.advance(FRAME)?;
                let events = &mut self.shell.pending_wayland_events;
                for pressed in [true, false] {
                    events.push_back(WindowEvent::PointerButton {
                        surface_id: surface_id.clone(),
                        x,
                        y,
                        button: BTN_LEFT,
                        pressed,
                    });
                }
            }
            PointerAction::Scroll { dx, dy } => events.push_back(WindowEvent::Scroll {
                surface_id,
                x,
                y,
                dx,
                dy,
            }),
        }
        self.shell.dispatch_wayland()?;
        self.shell.process_effects();
        self.settle()?;
        if action == PointerAction::Click {
            self.advance(FRAME)?;
        }
        self.await_child_surfaces()
    }

    /// Press the primary button at `(x0, y0)`, drag across `steps` frames to
    /// `(x1, y1)`, and release there.
    pub fn drag(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        steps: u32,
    ) -> Result<(), HarnessError> {
        self.drag_on(None, x0, y0, x1, y1, steps)
    }

    /// [`Self::drag`] on the child surface `surface` (an element's
    /// `surface`), whose coordinates are its own; the mounted surface when
    /// `None`.
    pub fn drag_on(
        &mut self,
        surface: Option<&str>,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        steps: u32,
    ) -> Result<(), HarnessError> {
        use mesh_core_presentation::WindowEvent;
        let surface = self.resolve_surface(surface)?;
        let surface_id: std::sync::Arc<str> = std::sync::Arc::from(surface.as_str());

        self.shell
            .pending_wayland_events
            .push_back(WindowEvent::PointerMove {
                surface_id: surface_id.clone(),
                x: x0,
                y: y0,
            });
        self.shell.dispatch_wayland()?;
        self.shell.process_effects();
        self.advance(FRAME)?;

        self.shell
            .pending_wayland_events
            .push_back(WindowEvent::PointerButton {
                surface_id: surface_id.clone(),
                x: x0,
                y: y0,
                button: BTN_LEFT,
                pressed: true,
            });
        self.shell.dispatch_wayland()?;
        self.shell.process_effects();
        self.settle()?;

        // Advance one frame per interpolated move so input coalescing does not
        // collapse intermediate drag positions.
        let steps = steps.max(1);
        for step in 1..=steps {
            let t = step as f32 / steps as f32;
            let x = x0 + (x1 - x0) * t;
            let y = y0 + (y1 - y0) * t;
            self.shell
                .pending_wayland_events
                .push_back(WindowEvent::PointerMove {
                    surface_id: surface_id.clone(),
                    x,
                    y,
                });
            self.shell.dispatch_wayland()?;
            self.shell.process_effects();
            self.advance(FRAME)?;
        }

        self.shell
            .pending_wayland_events
            .push_back(WindowEvent::PointerButton {
                surface_id,
                x: x1,
                y: y1,
                button: BTN_LEFT,
                pressed: false,
            });
        self.shell.dispatch_wayland()?;
        self.shell.process_effects();
        self.settle()?;
        self.advance(FRAME)?;
        self.await_child_surfaces()
    }

    /// A popover a press or hover asked for gets its surface a frame after
    /// the script state that opens it renders; a click runs that frame, and
    /// more run (a few at most) until the requested surfaces exist, so a test
    /// reads the opened popover straight after the pointer action.
    fn await_child_surfaces(&mut self) -> Result<(), HarnessError> {
        for _ in 0..3 {
            let runtime = self.component();
            let requested = runtime.component.child_surface_requests();
            let pending = requested.iter().any(|request| {
                !runtime
                    .children
                    .iter()
                    .any(|child| child.node_key == request.node_key && child.kind == request.kind)
            });
            if !pending {
                break;
            }
            self.advance(FRAME)?;
        }
        Ok(())
    }

    /// `surface` if the component owns it, else the mounted surface.
    pub(super) fn resolve_surface(&self, surface: Option<&str>) -> Result<String, HarnessError> {
        let Some(surface) = surface else {
            return Ok(self.surface_id.clone());
        };
        if surface == self.surface_id
            || self
                .component()
                .children
                .iter()
                .any(|child| &*child.target.surface_id == surface)
        {
            Ok(surface.to_string())
        } else {
            Err(HarnessError::NoElement(format!("surface {surface}")))
        }
    }

    /// The pointer leaves the surface (a child surface when named), then
    /// settle.
    pub fn pointer_leave(&mut self, surface: Option<&str>) -> Result<(), HarnessError> {
        let surface = self.resolve_surface(surface)?;
        self.shell.pending_wayland_events.push_back(
            mesh_core_presentation::WindowEvent::PointerLeave {
                surface_id: std::sync::Arc::from(surface.as_str()),
            },
        );
        self.shell.dispatch_wayland()?;
        self.shell.process_effects();
        self.settle()
    }

    /// The centre of the element `key` in its own surface's coordinates,
    /// and that surface when it is a child surface.
    pub fn element_centre(&self, key: &str) -> Result<(Option<String>, f32, f32), HarnessError> {
        let element = self
            .query_all(&ElementQuery {
                key: Some(key.to_string()),
                hidden: true,
                ..ElementQuery::default()
            })
            .pop()
            .ok_or_else(|| HarnessError::NoElement(format!("key {key}")))?;
        Ok((
            element.surface,
            element.rect.x + element.rect.width / 2.0,
            element.rect.y + element.rect.height / 2.0,
        ))
    }

    /// Press and release `key` (a DOM key name: `Enter`, `Tab`, `ArrowDown`,
    /// `a`, …) on the surface, which takes keyboard focus first, then settle.
    pub fn press(
        &mut self,
        key: &str,
        mods: mesh_core_presentation::KeyMods,
    ) -> Result<(), HarnessError> {
        use mesh_core_presentation::{WindowEvent, WindowKeyEvent};
        self.shell
            .claim_keyboard_focus_for_surface(&self.surface_id);
        let surface_id: std::sync::Arc<str> = std::sync::Arc::from(self.surface_id.as_str());
        self.shell
            .pending_wayland_events
            .push_back(WindowEvent::Key {
                surface_id: surface_id.clone(),
                event: WindowKeyEvent::Pressed(key.to_string(), mods),
            });
        self.shell
            .pending_wayland_events
            .push_back(WindowEvent::Key {
                surface_id,
                event: WindowKeyEvent::Released(key.to_string()),
            });
        self.shell.dispatch_wayland()?;
        self.settle()
    }

    /// Deliver `text` as committed text input to the focused element, as an
    /// input method would, then settle.
    pub fn type_text(&mut self, text: &str) -> Result<(), HarnessError> {
        self.shell
            .claim_keyboard_focus_for_surface(&self.surface_id);
        self.shell.pending_wayland_events.push_back(
            mesh_core_presentation::WindowEvent::TextInput {
                surface_id: std::sync::Arc::from(self.surface_id.as_str()),
                text: std::sync::Arc::from(text),
            },
        );
        self.shell.dispatch_wayland()?;
        self.settle()
    }

    /// Set what `module_id` reports about its own health, as its provider
    /// would through `mesh.diagnostics.degraded()` and its siblings.
    pub fn set_module_health(
        &mut self,
        module_id: &str,
        report: serde_json::Value,
    ) -> Result<(), HarnessError> {
        if !self.shell.set_stand_in_health_report(module_id, report) {
            return Err(HarnessError::Setup(format!(
                "health report for {module_id} needs an installed module and a state of healthy, degraded or unavailable"
            )));
        }
        self.settle()
    }

    /// Diagnostics the module under test raised, active ones only.
    pub fn diagnostics(&self) -> Vec<mesh_core_diagnostics::DiagnosticIssue> {
        self.shell
            .diagnostics
            .snapshot()
            .into_iter()
            .filter(|module| module.module_id == self.module_id)
            .flat_map(|module| module.instances)
            .flat_map(|instance| instance.active_issues)
            .collect()
    }
}

/// `key` is `ancestor` or a descendant of it in the runtime key path.
fn within_subtree(key: &str, ancestor: &str) -> bool {
    key == ancestor
        || key
            .strip_prefix(ancestor)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Put `replacement` where the node keyed `key` is in `tree`.
fn replace_subtree(
    tree: &mut mesh_core_elements::WidgetNode,
    key: &str,
    replacement: mesh_core_elements::WidgetNode,
) -> bool {
    let mut replacement = Some(replacement);
    replace_in(tree, key, &mut replacement);
    replacement.is_none()
}

fn replace_in(
    node: &mut mesh_core_elements::WidgetNode,
    key: &str,
    replacement: &mut Option<mesh_core_elements::WidgetNode>,
) {
    if replacement.is_none() {
        return;
    }
    if node.mesh_key() == Some(key) {
        if let Some(replacement) = replacement.take() {
            *node = replacement;
        }
        return;
    }
    for child in node.children.iter_mut() {
        replace_in(child, key, replacement);
    }
    // A popover's wrapper in the parent is projected hidden while its
    // content paints in the child surface; with the content in place, the
    // path to it is not hidden.
    if replacement.is_none() {
        if node.is_promoted_popover() || node.is_promoted_window() {
            node.attributes.remove(mesh_core_elements::Prop::Hidden);
        }
        node.accessibility.hidden = false;
        node.accessibility.visible = true;
    }
}

fn fixture_entry(module_dir: &Path, fixture: &str) -> Result<String, HarnessError> {
    let file = mesh_core_module::package::resolve_contained_module_file(
        &module_dir.join("tests"),
        fixture,
        "component test fixture",
    )
    .map_err(|error| HarnessError::Setup(error.to_string()))?;
    let root = module_dir
        .canonicalize()
        .map_err(|error| HarnessError::Setup(format!("fixture module: {error}")))?;
    let entry = file
        .strip_prefix(root)
        .ok()
        .filter(|path| {
            path.starts_with("tests") && path.extension().is_some_and(|ext| ext == "mesh")
        })
        .and_then(Path::to_str)
        .ok_or_else(|| HarnessError::Setup("fixture must be a .mesh file under tests/".into()))?;
    Ok(entry.to_owned())
}

fn module_failures(shell: &Shell, module_id: &str) -> String {
    let catalog = shell.frontend_catalog.snapshot().catalog;
    let failures = catalog
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.module_id == module_id)
        .map(|diagnostic| diagnostic.message.clone())
        .collect::<Vec<_>>();
    if failures.is_empty() {
        "it has no mountable entrypoint".to_string()
    } else {
        failures.join("; ")
    }
}

/// Copy the root graph to `config`, keeping its modules directory, and add a
/// profile that mounts only `module_id`.
fn write_private_config(
    graph_path: &Path,
    module_dir: &Path,
    config: &Path,
    module_id: &str,
    options: &MountOptions,
) -> Result<Option<PathBuf>, HarnessError> {
    let setup =
        |what: &str, error: &dyn std::fmt::Display| HarnessError::Setup(format!("{what}: {error}"));
    let source = std::fs::read_to_string(graph_path)
        .map_err(|error| setup(&format!("reading {}", graph_path.display()), &error))?;
    let mut graph: serde_json::Value = serde_json::from_str(&source)
        .map_err(|error| setup(&format!("parsing {}", graph_path.display()), &error))?;
    let graph_dir = graph_path
        .parent()
        .ok_or_else(|| HarnessError::Setup(format!("{} has no parent", graph_path.display())))?;
    let modules_dir = graph["mesh"]["modulesDir"].as_str().unwrap_or("modules");
    let modules = graph_dir
        .join(modules_dir)
        .canonicalize()
        .map_err(|error| setup("modules directory", &error))?;
    std::fs::create_dir_all(config.join("profiles"))
        .map_err(|error| setup("private config", &error))?;
    let config = config
        .canonicalize()
        .map_err(|error| setup("private config", &error))?;
    let installed = super::installation::stage_installs(graph_path, &config, &graph)?;
    graph["mesh"]["modulesDir"] =
        serde_json::Value::String(relative_path(&config, &modules).display().to_string());
    let mut settings = options.settings.clone();
    if !options.props.is_empty() {
        settings.insert(
            module_id.to_string(),
            serde_json::json!({ "props": { "global": options.props } }),
        );
    }
    // Providers are never started; the selections only resolve interfaces
    // that several installed modules implement.
    let providers = graph["mesh"]["providers"].clone();
    let manifest_path = installed
        .as_ref()
        .and_then(|inventory| inventory.module(module_id))
        .map_or_else(
            || module_dir.join("module.json"),
            |module| module.manifest_path.clone(),
        );
    let manifest: serde_json::Value = std::fs::read_to_string(manifest_path)
        .ok()
        .and_then(|source| serde_json::from_str(&source).ok())
        .unwrap_or_default();
    approve_declared_capabilities(&mut graph, module_id, &manifest);
    let icons = options.icons.clone().unwrap_or_else(|| {
        manifest["mesh"]["uses"]["resources"]["icons"]
            .as_array()
            .map(|packs| {
                packs
                    .iter()
                    .filter_map(|pack| pack.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    });
    let mut resources = serde_json::json!({ "icons": icons });
    if let Some(theme) = &options.theme {
        resources["theme"] = serde_json::Value::String(theme.clone());
    }
    let profile = serde_json::json!({
        "schemaVersion": 3,
        "backgroundServices": used_interface_modules(&modules, &manifest, installed.as_ref()),
        "resources": resources,
        "providers": if providers.is_object() { providers } else { serde_json::json!({}) },
        "roots": {
            format!("{module_id}#test"): {
                "module": module_id,
                "entrypoint": options.entrypoint.as_deref().unwrap_or("main"),
            }
        },
        "settings": settings,
    });
    let write = |name: &str, contents: String| {
        std::fs::write(config.join(name), contents).map_err(|error| setup(name, &error))
    };
    write("module.json", graph.to_string())?;
    write("settings.json", "{}".to_string())?;
    write("profiles/test.json", profile.to_string())?;
    write("active-profile", "test\n".to_string())?;
    Ok(installed.as_ref().and_then(|inventory| {
        super::installation::private_source(inventory, &config, module_id, module_dir)
    }))
}

/// Whether a module only contributes to a host's extension point. Its root's
/// `height: 100%` then means the host's slot, not the output.
fn is_embedded_contribution(module_dir: &Path) -> bool {
    std::fs::read_to_string(module_dir.join("module.json"))
        .ok()
        .and_then(|source| serde_json::from_str::<serde_json::Value>(&source).ok())
        .is_some_and(|manifest| {
            let mesh = &manifest["mesh"];
            mesh["surface"].is_null() && mesh["provides"]["extensionPoints"].is_object()
        })
}

/// Approve everything the module under test declares: its services are
/// stand-ins, and a test must not depend on what the installation's owner
/// approved.
fn approve_declared_capabilities(
    graph: &mut serde_json::Value,
    module_id: &str,
    manifest: &serde_json::Value,
) {
    let Some(approvals) = graph["mesh"]["capabilityApprovals"].as_object_mut() else {
        return;
    };
    let uses = &manifest["mesh"]["uses"];
    let declared = ["capabilities", "optionalCapabilities"]
        .iter()
        .filter_map(|key| uses[*key].as_array())
        .flatten();
    let approved = approvals
        .entry(module_id)
        .or_insert_with(|| serde_json::json!([]));
    if let Some(approved) = approved.as_array_mut() {
        for capability in declared {
            if !approved.contains(capability) {
                approved.push(capability.clone());
            }
        }
    }
}

/// The installed modules that declare an interface `manifest` uses, required
/// or optional, so every contract it names resolves and its capabilities
/// are known even where no installed composition selects a provider.
fn used_interface_modules(
    modules: &Path,
    manifest: &serde_json::Value,
    installed: Option<&mesh_core_module::package::InstalledModuleGraph>,
) -> Vec<String> {
    let uses = &manifest["mesh"]["uses"];
    let wanted: std::collections::BTreeSet<&str> = ["interfaces", "optionalInterfaces"]
        .iter()
        .filter_map(|key| uses[*key].as_object())
        .flat_map(|map| map.keys().map(String::as_str))
        .collect();
    let mut found = Vec::new();
    if let Some(inventory) = installed {
        for module in inventory.modules() {
            let mesh = &module.manifest.mesh;
            if module.kind == mesh_core_module::package::ModuleKind::Interface
                && mesh
                    .interface
                    .iter()
                    .chain(&mesh.interfaces)
                    .any(|decl| wanted.contains(decl.name.as_str()))
            {
                found.push(module.id.clone());
            }
        }
        found.sort();
        return found;
    }
    let Ok(kinds) = std::fs::read_dir(modules) else {
        return found;
    };
    for kind in kinds.flatten() {
        let Ok(entries) = std::fs::read_dir(kind.path()) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(source) = std::fs::read_to_string(entry.path().join("module.json")) else {
                continue;
            };
            let Ok(module) = serde_json::from_str::<serde_json::Value>(&source) else {
                continue;
            };
            if module["mesh"]["kind"] == "interface"
                && module["mesh"]["interface"]["name"]
                    .as_str()
                    .is_some_and(|name| wanted.contains(name))
                && let Some(name) = module["name"].as_str()
            {
                found.push(name.to_string());
            }
        }
    }
    found.sort();
    found
}

/// `to` relative to the directory `from`; both absolute and canonical.
pub(super) fn relative_path(from: &Path, to: &Path) -> PathBuf {
    let from: Vec<Component> = from.components().collect();
    let to: Vec<Component> = to.components().collect();
    let shared = from
        .iter()
        .zip(&to)
        .take_while(|(left, right)| left == right)
        .count();
    let mut path = PathBuf::new();
    for _ in shared..from.len() {
        path.push("..");
    }
    for component in &to[shared..] {
        path.push(component.as_os_str());
    }
    path
}

/// Process environment the private shell reads, restored on drop.
pub(super) struct EnvOverride {
    saved: Vec<(&'static str, Option<OsString>)>,
}

impl EnvOverride {
    pub(super) fn set(values: &[(&'static str, OsString)]) -> Self {
        let saved = values
            .iter()
            .map(|(name, value)| {
                let previous = std::env::var_os(name);
                // SAFETY: a harness is created and dropped on the test runner's
                // thread before and after the shell it configures; no other
                // thread of this process reads these variables meanwhile.
                unsafe { std::env::set_var(name, value) };
                (*name, previous)
            })
            .collect();
        Self { saved }
    }
}

impl Drop for EnvOverride {
    fn drop(&mut self) {
        for (name, previous) in self.saved.drain(..) {
            // SAFETY: see `EnvOverride::set`.
            unsafe {
                match previous {
                    Some(value) => std::env::set_var(name, value),
                    None => std::env::remove_var(name),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_promoted_popup_can_take_its_name_from_the_trigger_in_the_parent_surface() {
        use mesh_core_elements::{Prop, WidgetNode};

        let mut tree = WidgetNode::new("column");
        let mut trigger = WidgetNode::new("button");
        trigger.attributes.insert(Prop::Ref, "tools".into());
        trigger.attributes.insert(Prop::AriaLabel, "Tools".into());
        tree.children.push(trigger);
        let mut wrapper = WidgetNode::new("box");
        wrapper.mark_promoted_popover();
        wrapper.attributes.insert(Prop::Hidden, "true".into());
        let mut popup = WidgetNode::new("popover");
        popup.set_mesh_key("root/1/0");
        popup.attributes.insert(Prop::Open, "true".into());
        popup.attributes.insert(Prop::AnchorRef, "tools".into());
        wrapper.children.push(popup.clone());
        tree.children.push(wrapper);
        mesh_core_elements::normalize_accessibility(&mut tree);
        assert!(replace_subtree(&mut tree, "root/1/0", popup));
        let found = query::query_all(
            &tree,
            &ElementQuery {
                name: Some("Tools".into()),
                tag: Some("popover".into()),
                ..ElementQuery::default()
            },
        );
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn component_fixture_uses_only_module_local_mesh_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("tests/examples")).unwrap();
        for file in ["tests/examples/row.mesh", "tests/check.luau", "main.mesh"] {
            std::fs::write(root.join(file), "").unwrap();
        }
        assert_eq!(
            fixture_entry(root, "examples/row.mesh").unwrap(),
            "tests/examples/row.mesh"
        );
        for name in ["", "check.luau", "../main.mesh", "missing.mesh", "examples"] {
            assert!(fixture_entry(root, name).is_err(), "{name}");
        }
        let absolute = root.join("tests/examples/row.mesh");
        assert!(fixture_entry(root, absolute.to_str().unwrap()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn component_fixture_rejects_symlinked_files_directories_and_tests_root() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("tests")).unwrap();
        std::fs::create_dir(root.join("other")).unwrap();
        std::fs::write(root.join("other/view.mesh"), "").unwrap();
        symlink("../other/view.mesh", root.join("tests/view.mesh")).unwrap();
        symlink("../other", root.join("tests/nested")).unwrap();
        assert!(fixture_entry(root, "view.mesh").is_err());
        assert!(fixture_entry(root, "nested/view.mesh").is_err());
        std::fs::rename(root.join("tests"), root.join("old")).unwrap();
        symlink("other", root.join("tests")).unwrap();
        assert!(fixture_entry(root, "view.mesh").is_err());
    }

    #[test]
    fn relative_path_climbs_to_the_shared_ancestor() {
        assert_eq!(
            relative_path(Path::new("/tmp/a/config"), Path::new("/home/me/modules")),
            PathBuf::from("../../../home/me/modules")
        );
        assert_eq!(
            relative_path(Path::new("/x/config"), Path::new("/x/modules")),
            PathBuf::from("../modules")
        );
    }
}

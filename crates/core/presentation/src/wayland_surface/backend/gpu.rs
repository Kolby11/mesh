//! Descriptor-only Wayland integration for render-thread GPU scenes.
//! EGL targets and copies stay on the scene worker; protocol buffer release
//! leases prevent worker texture reuse while the compositor holds the storage.

use super::*;
use mesh_core_render::DamageRect;
use mesh_core_render::gpu::DRM_FORMAT_ABGR8888;
use mesh_core_render::gpu::capture::{CaptureSupport, FrameImporter};
use super::gpu_health::{FaultResponse, GpuFault, GpuHealth, stall_deadline};
use mesh_core_render::gpu::scene::{
    GpuBufferRelease, GpuSceneError, GpuSceneOutput, GpuSceneRenderer, InjectedFault,
};
use mesh_core_render::prepared_scene::SceneCanvas;
use mesh_core_render::scene_thread::{SceneRenderThread, SceneSubmitError, SceneSurface};
use smallvec::SmallVec;
use smithay_client_toolkit::dmabuf::{DmabufFeedback, DmabufHandler, DmabufState};
use std::collections::HashMap;
use std::collections::{HashSet, VecDeque};
use std::os::fd::AsFd;
use std::sync::Arc;
use wayland_client::globals::GlobalList;
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_protocols::wp::linux_dmabuf::zv1::client::{
    zwp_linux_buffer_params_v1, zwp_linux_dmabuf_feedback_v1::ZwpLinuxDmabufFeedbackV1,
};

const DMABUF_RING_MAX: usize = 3;

/// Dmabuf protocol state kept on [`State`] so dispatch can reach it.
pub(in crate::wayland_surface) struct DmabufProtocol {
    pub(in crate::wayland_surface) state: DmabufState,
    pub(in crate::wayland_surface) feedback: Option<DmabufFeedback>,
    /// `wl_buffer`s attached and not yet released by the compositor.
    pub(in crate::wayland_surface) busy: HashSet<ObjectId>,
    releases: HashMap<ObjectId, GpuBufferRelease>,
    idle_imports: VecDeque<(u64, ImportedBuffer)>,
    /// Whether `wp_viewporter` can crop an oversized buffer to the rendered
    /// extent, which lets the scene worker allocate in size classes.
    size_classes: bool,
}

impl DmabufProtocol {
    pub(in crate::wayland_surface) fn bind(globals: &GlobalList, qh: &QueueHandle<State>) -> Self {
        let state = DmabufState::new(globals, qh);
        // Version 4 reports the main device in feedback; the object only has
        // to live until the first `done`, so its handle is not retained.
        let _ = state.get_default_feedback(qh);
        let size_classes = globals
            .contents()
            .with_list(|list| list.iter().any(|global| global.interface == "wp_viewporter"));
        Self {
            state,
            feedback: None,
            busy: HashSet::new(),
            releases: HashMap::new(),
            idle_imports: VecDeque::new(),
            size_classes,
        }
    }

    fn main_device(&self) -> Option<u64> {
        self.feedback
            .as_ref()
            .map(|feedback| feedback.main_device() as u64)
            .filter(|device| *device != 0)
    }

    fn accepts(&self, fourcc: u32, modifier: u64) -> bool {
        let matches = |format: u32, candidate: u64| format == fourcc && candidate == modifier;
        match &self.feedback {
            Some(feedback) => feedback
                .format_table()
                .iter()
                .any(|entry| matches(entry.format, entry.modifier)),
            None => self
                .state
                .modifiers()
                .iter()
                .any(|entry| matches(entry.format, entry.modifier)),
        }
    }
}

impl DmabufHandler for State {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf.state
    }

    fn dmabuf_feedback(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        proxy: &ZwpLinuxDmabufFeedbackV1,
        feedback: DmabufFeedback,
    ) {
        self.dmabuf.feedback = Some(feedback);
        proxy.destroy();
    }

    fn created(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _params: &zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1,
        _buffer: WlBuffer,
    ) {
        // Buffers are created with `create_immed`.
    }

    fn failed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _params: &zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1,
    ) {
        tracing::warn!("gpu present: compositor rejected a dmabuf buffer");
    }

    fn released(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, buffer: &WlBuffer) {
        self.dmabuf.busy.remove(&buffer.id());
        if let Some(release) = self.dmabuf.releases.remove(&buffer.id()) {
            release.release();
        }
    }
}

smithay_client_toolkit::delegate_dmabuf!(State);

/// A started scene worker plus the eventfd it signals after publishing a
/// frame, so the shell's blocking wait wakes for completion.
pub(in crate::wayland_surface) struct GpuRuntime {
    importer: Option<FrameImporter>,
    worker: Arc<SceneRenderThread<GpuSceneRenderer>>,
    wake: Arc<std::os::fd::OwnedFd>,
    description: String,
    /// The worker's finished-render count and when it last changed.
    progress: std::cell::Cell<(u64, Option<Instant>)>,
    /// Canvases whose retirement reaches this worker. A canvas that outlives
    /// a replaced worker is adopted on its next submission.
    adopted: Arc<std::sync::Mutex<std::collections::BTreeSet<SceneSurface>>>,
}

impl GpuRuntime {
    /// When the worker last finished a render, as observed by this thread.
    fn last_progress(&self, now: Instant) -> Option<Instant> {
        let (seen, at) = self.progress.get();
        let finished = self.worker.renders_finished();
        if finished == seen {
            return at;
        }
        self.progress.set((finished, Some(now)));
        Some(now)
    }

    fn adopt(&self, canvas: &mut SceneCanvas) {
        if !self.adopted.lock().unwrap().insert(canvas.surface) {
            return;
        }
        let worker = Arc::clone(&self.worker);
        let adopted = Arc::clone(&self.adopted);
        canvas.on_retire(move |surface| {
            adopted.lock().unwrap().remove(&surface);
            worker.remove_surface(surface);
        });
    }
}

/// Whether this backend renders on the GPU, and why not when it does not.
/// The path is resolved on the first canvas request. A runtime fault follows
/// [`GpuHealth`]: it costs one frame, suspends the path until a retry, or,
/// after repeated device or allocation failures, disables it for the session.
pub(in crate::wayland_surface) struct GpuPresenter {
    state: GpuState,
    health: GpuHealth,
}

enum GpuState {
    Untried,
    /// EGL and the scene worker initializing on a helper thread since the
    /// connection was made; the first canvas request waits for it.
    Starting(std::thread::JoinHandle<Result<StartedWorker, String>>),
    Ready(GpuRuntime),
    Suspended(Suspension),
    Unavailable(String),
}

/// The GPU path paused after a fault; surfaces paint on the CPU meanwhile.
struct Suspension {
    reason: String,
    retry_at: Instant,
    /// The worker to resume with once it is idle: one that stalled, or one
    /// whose frames kept failing. An exited worker is replaced.
    paused: Option<GpuRuntime>,
    /// The replacement worker initializing off the UI thread.
    restart: Option<std::thread::JoinHandle<Result<StartedWorker, String>>>,
}

/// A scene worker whose formats are not yet checked against the compositor.
pub(in crate::wayland_surface) struct StartedWorker {
    capture_support: Option<CaptureSupport>,
    worker: SceneRenderThread<GpuSceneRenderer>,
    wake: Arc<std::os::fd::OwnedFd>,
    planes: mesh_core_render::gpu::DmabufPlanes,
    device: u64,
}

impl GpuPresenter {
    pub(in crate::wayland_surface) fn new() -> Self {
        Self {
            state: GpuState::Untried,
            health: GpuHealth::default(),
        }
    }

    fn runtime(&mut self, dmabuf: &DmabufProtocol) -> Option<&GpuRuntime> {
        self.resolve(dmabuf);
        match &self.state {
            GpuState::Ready(runtime) => Some(runtime),
            _ => None,
        }
    }

    pub(in crate::wayland_surface) fn worker(
        &mut self,
        dmabuf: &DmabufProtocol,
    ) -> Option<&Arc<SceneRenderThread<GpuSceneRenderer>>> {
        self.runtime(dmabuf).map(|runtime| &runtime.worker)
    }

    fn ready(&self) -> Option<&GpuRuntime> {
        match &self.state {
            GpuState::Ready(runtime) => Some(runtime),
            _ => None,
        }
    }

    pub(in crate::wayland_surface) fn wake_fd(&self) -> Option<&std::os::fd::OwnedFd> {
        match &self.state {
            GpuState::Ready(runtime) => Some(&runtime.wake),
            _ => None,
        }
    }

    /// Start initializing the GPU path in the background, so EGL setup
    /// overlaps the shell's startup instead of its first paint.
    pub(in crate::wayland_surface) fn prestart(&mut self, dmabuf: &DmabufProtocol) {
        if !matches!(self.state, GpuState::Untried) {
            return;
        }
        if let Ok(start) = Self::spawn_start(dmabuf) {
            self.state = GpuState::Starting(start);
        }
    }

    fn spawn_start(
        dmabuf: &DmabufProtocol,
    ) -> Result<std::thread::JoinHandle<Result<StartedWorker, String>>, String> {
        let (device, size_classes) = Self::device(dmabuf)?;
        std::thread::Builder::new()
            .name("mesh-gpu-start".into())
            .spawn(move || Self::spawn_worker(device, size_classes))
            .map_err(|error| format!("GPU initialization thread: {error}"))
    }

    fn resolve(&mut self, dmabuf: &DmabufProtocol) {
        match &self.state {
            GpuState::Starting(_) => {
                let GpuState::Starting(start) =
                    std::mem::replace(&mut self.state, GpuState::Untried)
                else {
                    unreachable!("matched above");
                };
                let started = start
                    .join()
                    .unwrap_or_else(|_| Err("GPU initialization panicked".into()));
                self.state = Self::started_state(started.and_then(|started| Self::finish(started, dmabuf)));
            }
            GpuState::Untried => {
                self.state = Self::started_state(Self::start(dmabuf));
            }
            GpuState::Suspended(_) => self.retry(dmabuf, Instant::now()),
            GpuState::Ready(_) | GpuState::Unavailable(_) => {}
        }
    }

    fn started_state(started: Result<GpuRuntime, String>) -> GpuState {
        match started {
            Ok(runtime) => {
                tracing::info!("render path: GPU ({})", runtime.description);
                GpuState::Ready(runtime)
            }
            Err(reason) => {
                tracing::info!("render path: CPU/SHM ({reason})");
                GpuState::Unavailable(reason)
            }
        }
    }

    /// Return a suspended path to the GPU once its backoff has passed: a
    /// paused worker when it is idle again, otherwise a replacement worker
    /// that initializes off this thread.
    fn retry(&mut self, dmabuf: &DmabufProtocol, now: Instant) {
        let GpuState::Suspended(suspension) = &mut self.state else {
            return;
        };
        if now < suspension.retry_at {
            return;
        }
        if let Some(runtime) = &suspension.paused {
            if !runtime.worker.is_closed() {
                if !runtime.worker.is_idle() {
                    return;
                }
                let runtime = suspension.paused.take().expect("checked above");
                tracing::info!(
                    "render path: GPU ({}), resumed after: {}",
                    runtime.description,
                    suspension.reason
                );
                self.state = GpuState::Ready(runtime);
                return;
            }
            // Canvases still hold the exited worker; it is joined when the
            // last of them retires.
            suspension.paused = None;
        }
        let Some(restart) = suspension.restart.take() else {
            match Self::spawn_start(dmabuf) {
                Ok(restart) => suspension.restart = Some(restart),
                Err(reason) => {
                    self.fault(GpuFault::Device, &reason, now);
                }
            }
            return;
        };
        if !restart.is_finished() {
            suspension.restart = Some(restart);
            return;
        }
        let started = restart
            .join()
            .unwrap_or_else(|_| Err("GPU initialization panicked".into()));
        match started.and_then(|started| Self::finish(started, dmabuf)) {
            Ok(runtime) => {
                tracing::info!(
                    "render path: GPU ({}), restarted after: {}",
                    runtime.description,
                    suspension.reason
                );
                self.state = GpuState::Ready(runtime);
            }
            Err(reason) => {
                self.fault(GpuFault::Device, &reason, now);
            }
        }
    }

    pub(in crate::wayland_surface) fn render_path(&mut self, dmabuf: &DmabufProtocol) -> String {
        self.report(dmabuf).to_string()
    }

    pub(in crate::wayland_surface) fn report(
        &mut self,
        dmabuf: &DmabufProtocol,
    ) -> crate::RenderPathReport {
        self.resolve(dmabuf);
        let (state, detail, retry_in) = match &self.state {
            GpuState::Ready(runtime) => {
                (crate::RenderPathState::Gpu, runtime.description.clone(), None)
            }
            GpuState::Suspended(suspension) => (
                crate::RenderPathState::Suspended,
                suspension.reason.clone(),
                Some(
                    suspension
                        .retry_at
                        .saturating_duration_since(Instant::now()),
                ),
            ),
            GpuState::Unavailable(reason) => {
                (crate::RenderPathState::Unavailable, reason.clone(), None)
            }
            GpuState::Untried | GpuState::Starting(_) => unreachable!("resolved above"),
        };
        crate::RenderPathReport {
            state,
            detail,
            retry_in,
            faults: self.health.total_faults(),
            last_fault: self.health.last_fault().map(str::to_owned),
        }
    }

    /// Apply the fault policy. Returns whether the GPU path still serves
    /// frames, in which case only the failed frame is lost.
    fn fault(
        &mut self,
        fault: GpuFault,
        reason: &str,
        now: Instant,
    ) -> bool {
        match self.health.record_fault(fault, reason, now) {
            FaultResponse::RepaintFrame => {
                tracing::warn!("gpu present: frame failed ({reason}); repainting it on the GPU");
                true
            }
            FaultResponse::Suspend { backoff, restart } => {
                tracing::warn!(
                    "render path: CPU/SHM, GPU suspended ({reason}); retrying in {}s",
                    backoff.as_secs()
                );
                let previous = std::mem::replace(&mut self.state, GpuState::Untried);
                let paused = match previous {
                    GpuState::Ready(runtime) if !restart => Some(runtime),
                    _ => None,
                };
                self.state = GpuState::Suspended(Suspension {
                    reason: reason.to_owned(),
                    retry_at: now + backoff,
                    paused,
                    restart: None,
                });
                false
            }
            FaultResponse::Disable => {
                tracing::error!(
                    "render path: CPU/SHM, GPU disabled for this session after {} faults (last: {reason})",
                    self.health.total_faults()
                );
                self.state = GpuState::Unavailable(format!(
                    "disabled after repeated GPU failures, last: {reason}"
                ));
                false
            }
        }
    }

    fn start(dmabuf: &DmabufProtocol) -> Result<GpuRuntime, String> {
        let (device, size_classes) = Self::device(dmabuf)?;
        Self::finish(Self::spawn_worker(device, size_classes)?, dmabuf)
    }

    fn device(dmabuf: &DmabufProtocol) -> Result<(u64, bool), String> {
        if std::env::var("MESH_RENDER_GPU").is_ok_and(|value| value == "0") {
            return Err("MESH_RENDER_GPU=0".into());
        }
        if dmabuf.state.version().is_none() {
            return Err("compositor lacks zwp_linux_dmabuf_v1".into());
        }
        let device = dmabuf
            .main_device()
            .ok_or("compositor reported no dmabuf main device")?;
        Ok((device, dmabuf.size_classes))
    }

    fn spawn_worker(device: u64, size_classes: bool) -> Result<StartedWorker, String> {
        let wake = Arc::new(
            rustix::event::eventfd(
                0,
                rustix::event::EventfdFlags::CLOEXEC | rustix::event::EventfdFlags::NONBLOCK,
            )
            .map_err(|error| format!("scene wake eventfd: {error}"))?,
        );
        let signal = Arc::clone(&wake);
        let (send_probe, probe) = std::sync::mpsc::sync_channel(1);
        let worker = SceneRenderThread::spawn(
            64,
            move || {
                let mut renderer = GpuSceneRenderer::new(device, size_classes)?;
                let planes = renderer.probe()?;
                if let Some(fault) = injected_fault() {
                    renderer.inject_fault(fault);
                }
                let capture = renderer.capture_support(device, &planes);
                let _ = send_probe.send((planes, capture));
                Ok(renderer)
            },
            move || {
                let _ = rustix::io::write(&*signal, &1u64.to_ne_bytes());
            },
        )
        .map_err(|error| {
            format!(
                "EGL/Ganesh context or dmabuf export unavailable on the compositor device: {error:?}"
            )
        })?;
        let (planes, capture_support) = probe.recv().map_err(|error| error.to_string())?;
        Ok(StartedWorker {
            capture_support,
            worker,
            wake,
            planes,
            device,
        })
    }

    fn finish(started: StartedWorker, dmabuf: &DmabufProtocol) -> Result<GpuRuntime, String> {
        let StartedWorker {
            capture_support,
            worker,
            wake,
            planes,
            device,
        } = started;
        if planes.fourcc != DRM_FORMAT_ABGR8888 || !dmabuf.accepts(planes.fourcc, planes.modifier) {
            return Err(format!(
                "compositor does not import format {:#x} modifier {:#x}",
                planes.fourcc, planes.modifier
            ));
        }
        let worker = Arc::new(worker);
        Ok(GpuRuntime {
            importer: capture_support.map(|support| FrameImporter::new(&worker, support)),
            worker,
            wake,
            description: format!(
                "device {device:#x}, format {:#x}, modifier {:#x}",
                planes.fourcc, planes.modifier
            ),
            progress: Default::default(),
            adopted: Arc::default(),
        })
    }
}

/// `MESH_GPU_INJECT_FAULT` plants one fault in the first scene worker of the
/// process, so a restarted worker is healthy. See [`InjectedFault::parse`].
fn injected_fault() -> Option<InjectedFault> {
    static TAKEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let spec = std::env::var("MESH_GPU_INJECT_FAULT").ok()?;
    if TAKEN.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return None;
    }
    let fault = InjectedFault::parse(&spec);
    if fault.is_none() {
        tracing::warn!("ignoring MESH_GPU_INJECT_FAULT={spec}: expected stall:<render>:<ms> or error:<render>");
    }
    fault
}

/// Which faults lose the context or the compositor's import, and which lose
/// only the frame that hit them.
fn scene_error_fault(error: &GpuSceneError) -> GpuFault {
    match error {
        GpuSceneError::ResourceBudget
        | GpuSceneError::BuffersBusy
        | GpuSceneError::Gpu(mesh_core_render::gpu::GpuError::SurfaceAllocation { .. }) => {
            GpuFault::Frame
        }
        GpuSceneError::Gpu(_) | GpuSceneError::Descriptor(_) | GpuSceneError::Injected => {
            GpuFault::Device
        }
    }
}

fn submit_error_fault(error: SceneSubmitError) -> GpuFault {
    match error {
        SceneSubmitError::Closed => GpuFault::Device,
        SceneSubmitError::ResourceRevisionMismatch
        | SceneSubmitError::MissingSurfaceExtent
        | SceneSubmitError::SurfaceRemoved
        | SceneSubmitError::SurfaceCapacity
        | SceneSubmitError::CommitExhausted => GpuFault::Frame,
    }
}

pub(super) struct ImportedBuffer(WlBuffer);

impl Drop for ImportedBuffer {
    fn drop(&mut self) {
        self.0.destroy();
    }
}

pub(super) struct DmabufSlot {
    generation: u64,
    output: GpuSceneOutput,
    buffer: ImportedBuffer,
    pending_damage: SmallVec<[DamageRect; MAX_PROTOCOL_DAMAGE_RECTS]>,
}

impl DmabufSlot {
    pub(super) fn buffer(&self) -> &WlBuffer {
        &self.buffer.0
    }
}

/// The dmabuf buffers one surface presents from, all of the retained
/// target's size.
#[derive(Default)]
pub(in crate::wayland_surface) struct DmabufRing {
    pub(super) slots: Vec<DmabufSlot>,
    size: Option<(u32, u32)>,
}

impl DmabufRing {
    pub(in crate::wayland_surface) fn retire(&mut self, dmabuf: &mut DmabufProtocol) {
        for slot in self.slots.drain(..) {
            let id = slot.buffer().id();
            let busy = dmabuf.busy.remove(&id);
            if let Some(release) = dmabuf.releases.remove(&id) {
                release.retire();
            } else if !busy
                && u64::from(slot.output.width) * u64::from(slot.output.height) <= 2 * 1024 * 1024
            {
                // A protocol import can be attached to a different wl_surface once
                // released. Keep the import by texture ID and drop this output’s descriptors.
                if dmabuf.idle_imports.len() == 4 {
                    dmabuf.idle_imports.pop_front();
                }
                dmabuf
                    .idle_imports
                    .push_back((slot.output.target, slot.buffer));
            }
        }
    }

    pub(super) fn slot(&self, index: usize) -> &DmabufSlot {
        &self.slots[index]
    }

    pub(super) fn generation(&self, index: usize) -> u64 {
        self.slots[index].generation
    }

    pub(super) fn restore_damage(
        &mut self,
        index: usize,
        copied: &[DamageRect],
        bounds: DamageRect,
    ) {
        if let Some(slot) = self.slots.get_mut(index) {
            restore_pending_damage(&mut slot.pending_damage, copied, bounds);
        }
    }

    pub(super) fn has_free_slot(&self, busy: &HashSet<ObjectId>) -> bool {
        self.slots
            .iter()
            .any(|slot| !busy.contains(&slot.buffer().id()))
    }

    /// Import only owned descriptors. Raster, copies, fences and texture
    /// destruction run on the scene worker, never in the Wayland dispatcher.
    pub(super) fn prepare(
        &mut self,
        dmabuf: &mut DmabufProtocol,
        qh: &QueueHandle<State>,
        generations: &mut SurfaceGenerations,
        output: GpuSceneOutput,
    ) -> Result<Option<(usize, SmallVec<[DamageRect; MAX_PROTOCOL_DAMAGE_RECTS]>)>, PresentationError>
    {
        let size = (output.width, output.height);
        if self.size != Some(size) {
            self.retire(dmabuf);
            self.size = Some(size);
        }
        let index = self
            .slots
            .iter()
            .position(|slot| !dmabuf.busy.contains(&slot.buffer().id()))
            .unwrap_or(self.slots.len());
        if index >= DMABUF_RING_MAX {
            return Ok(None);
        }
        let planes = &output.planes;
        if !dmabuf.accepts(planes.fourcc, planes.modifier) {
            return Err(PresentationError::BufferAlloc(format!(
                "compositor does not import format {:#x} modifier {:#x}",
                planes.fourcc, planes.modifier
            )));
        }
        // The worker exports a target again only after the compositor
        // released it, so its buffer can be attached again without a new
        // import.
        if let Some(index) = self.slots.iter().position(|slot| {
            slot.output.target == output.target && !dmabuf.busy.contains(&slot.buffer().id())
        }) {
            let generation = generations.allocate_buffer()?;
            let copied = output.damage.iter().copied().collect();
            let slot = &mut self.slots[index];
            slot.generation = generation;
            slot.output = output;
            slot.pending_damage.clear();
            return Ok(Some((index, copied)));
        }
        let generation = generations.allocate_buffer()?;
        let buffer = if let Some(index) = dmabuf
            .idle_imports
            .iter()
            .position(|(id, _)| *id == output.target)
        {
            dmabuf.idle_imports.remove(index).unwrap().1
        } else {
        let params = dmabuf
            .state
            .create_params(qh)
            .map_err(|error| PresentationError::BufferAlloc(format!("dmabuf params: {error}")))?;
        for (index, plane) in planes.planes.iter().enumerate() {
            params.add(
                plane.fd.as_fd(),
                index as u32,
                plane.offset,
                plane.stride,
                planes.modifier,
            );
        }
        let (buffer, params) = params.create_immed(
            size.0 as i32,
            size.1 as i32,
            planes.fourcc,
            zwp_linux_buffer_params_v1::Flags::empty(),
            qh,
        );
        params.destroy();
            ImportedBuffer(buffer)
        };
        let copied = output.damage.iter().copied().collect();
        let slot = DmabufSlot {
            generation,
            output,
            buffer,
            pending_damage: SmallVec::new(),
        };
        if index == self.slots.len() {
            self.slots.push(slot);
        } else {
            self.slots[index] = slot;
        }
        Ok(Some((index, copied)))
    }

    pub(super) fn mark_attached(&self, index: usize, dmabuf: &mut DmabufProtocol) {
        let slot = &self.slots[index];
        dmabuf
            .releases
            .insert(slot.buffer().id(), slot.output.attached());
    }
}

impl WaylandSurfaceBackend {
    pub(crate) fn frame_importer(&self) -> Option<FrameImporter> {
        self.gpu.ready()?.importer.clone()
    }

    pub fn gpu_available(&mut self) -> bool {
        self.gpu.worker(&self.state.dmabuf).is_some()
    }

    /// Which render path is active and why, for diagnostics.
    pub fn render_path(&mut self) -> String {
        self.gpu.render_path(&self.state.dmabuf)
    }

    pub fn render_path_report(&mut self) -> crate::RenderPathReport {
        self.gpu.report(&self.state.dmabuf)
    }

    pub fn allocate_scene_canvas(&mut self, width: u32, height: u32) -> Option<SceneCanvas> {
        let runtime = self.gpu.runtime(&self.state.dmabuf)?;
        let mut canvas = SceneCanvas::new(width.max(1), height.max(1))?;
        runtime.adopt(&mut canvas);
        Some(canvas)
    }

    /// Apply the fault policy. When it takes the GPU path away, every frame
    /// in flight is reported unpresented so its surface repaints on the CPU.
    fn gpu_fault(&mut self, fault: GpuFault, reason: &str) {
        if !self.gpu.fault(fault, reason, Instant::now()) {
            self.gpu_unavailable_fails_pending();
        }
    }

    fn gpu_unavailable_fails_pending(&mut self) {
        for pending in std::mem::take(&mut self.scene_pending) {
            self.scene_results.push(crate::SceneCompletion {
                surface_id: pending.surface_id,
                presented: false,
            });
        }
    }
}

/// A frame handed to the scene worker and not yet imported by the compositor.
pub(in crate::wayland_surface) struct PendingScene {
    surface_id: String,
    scene: mesh_core_render::scene_thread::SceneSurface,
    commit: u64,
    /// Compositor object the frame was painted for; a recreated role must
    /// not receive pixels recorded for its predecessor.
    object: u64,
    logical_size: (u32, u32),
    scale: mesh_core_render::FractionalScale,
    damage: Vec<DamageRect>,
    submitted: Instant,
    submitted_at: Instant,
    origins: crate::PresentationOrigins,
    waiting_for_release: bool,
}

impl WaylandSurfaceBackend {
    /// Hand the finished recording to the worker. The commit, import and
    /// attach happen in [`Self::poll_scene_completions`] once the worker
    /// publishes the fenced output, so the caller can start its next frame.
    pub(super) fn submit_scene(
        &mut self,
        surface_id: &str,
        scene: &mut SceneCanvas,
        damage: &[DamageRect],
        submitted_at: Instant,
        origins: crate::PresentationOrigins,
    ) -> PresentStatus {
        if self.scene_in_flight(surface_id) {
            return PresentStatus::NotReady;
        }
        let Some(runtime) = self.gpu.runtime(&self.state.dmabuf) else {
            return PresentStatus::NotReady;
        };
        runtime.adopt(scene);
        let worker = Arc::clone(&runtime.worker);
        let Some(entry) = self.state.surfaces.get(surface_id) else {
            return PresentStatus::SurfaceMissing;
        };
        let scale = mesh_core_render::FractionalScale::new(entry.scale);
        let object = entry.surface_generation().object;
        let logical_size = entry.resolved_extent(self.output_logical_size_for_surface(surface_id));
        scene.include_damage(damage);
        let Some(snapshot) = scene.snapshot(scale) else {
            self.submit_failed(surface_id, GpuFault::Frame, "scene recording is incomplete");
            return PresentStatus::NotReady;
        };
        match worker.submit(snapshot) {
            Ok(commit) => {
                self.scene_pending.push(PendingScene {
                    surface_id: surface_id.to_string(),
                    scene: scene.surface,
                    commit,
                    object,
                    logical_size,
                    scale,
                    damage: damage.to_vec(),
                    submitted: Instant::now(),
                    submitted_at,
                    origins,
                    waiting_for_release: false,
                });
                PresentStatus::Submitted
            }
            Err(error) => {
                self.submit_failed(
                    surface_id,
                    submit_error_fault(error),
                    &format!("scene submit: {error:?}"),
                );
                PresentStatus::NotReady
            }
        }
    }

    /// The frame never reached the worker; its surface repaints whichever
    /// path the policy leaves active.
    fn submit_failed(&mut self, surface_id: &str, fault: GpuFault, reason: &str) {
        self.gpu_fault(fault, reason);
        self.scene_results.push(crate::SceneCompletion {
            surface_id: surface_id.to_string(),
            presented: false,
        });
    }

    pub(super) fn scene_in_flight(&self, surface_id: &str) -> bool {
        self.scene_pending
            .iter()
            .any(|pending| pending.surface_id == surface_id)
    }

    /// When the oldest queued/active job counts as a worker stall. Completed
    /// and release-blocked frames wait for protocol events instead.
    pub(super) fn scene_deadline(&self) -> Option<Instant> {
        let runtime = self.gpu.ready()?;
        let progress = runtime.last_progress(Instant::now());
        self.scene_pending
            .iter()
            .filter(|pending| {
                runtime
                    .worker
                    .completion_pending(pending.scene, pending.commit)
            })
            .map(|pending| stall_deadline(pending.submitted, progress))
            .min()
    }

    /// Forget in-flight frames of a hidden or destroyed surface. The worker
    /// output is dropped unseen, which returns its buffer lease.
    pub(crate) fn cancel_scene(&mut self, surface_id: &str) {
        self.scene_pending
            .retain(|pending| pending.surface_id != surface_id);
    }

    /// Import and commit every frame the worker has published. Frames commit
    /// in submission order, and a popup never commits before a still-pending
    /// parent. Outcomes accumulate for the shell to drain.
    pub(super) fn poll_scene_completions(&mut self) {
        if let Some(fd) = self.gpu.wake_fd() {
            let mut counter = [0u8; 8];
            let _ = rustix::io::read(fd, &mut counter);
        }
        if self.scene_pending.is_empty() {
            return;
        }
        let now = Instant::now();
        let Some((worker, progress)) = self
            .gpu
            .runtime(&self.state.dmabuf)
            .map(|runtime| (Arc::clone(&runtime.worker), runtime.last_progress(now)))
        else {
            for pending in std::mem::take(&mut self.scene_pending) {
                self.scene_results.push(crate::SceneCompletion {
                    surface_id: pending.surface_id,
                    presented: false,
                });
            }
            return;
        };
        let pending = std::mem::take(&mut self.scene_pending);
        let mut waiting: Vec<PendingScene> = Vec::new();
        let mut any_presented = false;
        for mut pending in pending {
            if self.gpu.ready().is_none() {
                // A fault earlier in this pass took the GPU path away.
                waiting.push(pending);
                continue;
            }
            let Some(entry) = self.state.surfaces.get(&pending.surface_id).filter(|entry| {
                // A toplevel may commit a frame laid out for the size it had
                // when the frame began: during a drag resize every frame would
                // otherwise be superseded before it reached the screen. Layer
                // surfaces and popups present only at their current extent.
                let extent_current = matches!(entry.role, WaylandRole::Window(_))
                    || entry.resolved_extent(
                        self.output_logical_size_for_surface(&pending.surface_id),
                    ) == pending.logical_size;
                entry.configured
                    && entry.surface_generation().object == pending.object
                    && mesh_core_render::FractionalScale::new(entry.scale) == pending.scale
                    && extent_current
                    && worker.is_current(pending.scene, pending.commit)
            }) else {
                self.scene_results.push(crate::SceneCompletion {
                    surface_id: pending.surface_id,
                    presented: false,
                });
                continue;
            };
            if let WaylandRole::Popup(role) = &entry.role
                && waiting.iter().any(|earlier| earlier.surface_id == role.parent_id)
            {
                waiting.push(pending);
                continue;
            }
            if pending.waiting_for_release {
                if !entry.dmabuf_slot_available(&self.state.dmabuf.busy) {
                    waiting.push(pending);
                    continue;
                }
                if !worker.retry_failed(pending.scene, pending.commit) {
                    self.scene_results.push(crate::SceneCompletion {
                        surface_id: pending.surface_id,
                        presented: false,
                    });
                    continue;
                }
                pending.waiting_for_release = false;
                pending.submitted = Instant::now();
                waiting.push(pending);
                continue;
            }
            let in_progress = worker.completion_pending(pending.scene, pending.commit);
            let Some(done) = worker.take_completed(pending.scene) else {
                if !in_progress {
                    self.scene_results.push(crate::SceneCompletion {
                        surface_id: pending.surface_id,
                        presented: false,
                    });
                } else if now > stall_deadline(pending.submitted, progress) {
                    waiting.push(pending);
                    self.gpu_fault(
                        GpuFault::Stall,
                        &format!(
                            "scene worker finished no frame for {}s",
                            super::gpu_health::STALL_DEADLINE.as_secs()
                        ),
                    );
                } else {
                    waiting.push(pending);
                }
                continue;
            };
            if done.commit == pending.commit
                && matches!(
                    done.output,
                    Err(mesh_core_render::gpu::scene::GpuSceneError::BuffersBusy)
                )
            {
                let Some(entry) = self.state.surfaces.get_mut(&pending.surface_id)
                else {
                    self.scene_results.push(crate::SceneCompletion {
                        surface_id: pending.surface_id,
                        presented: false,
                    });
                    continue;
                };
                entry.mark_buffer_backpressured();
                pending.waiting_for_release = true;
                if entry.dmabuf_slot_available(&self.state.dmabuf.busy) {
                    if !worker.retry_failed(pending.scene, pending.commit) {
                        self.scene_results.push(crate::SceneCompletion {
                            surface_id: pending.surface_id,
                            presented: false,
                        });
                        continue;
                    }
                    pending.waiting_for_release = false;
                    pending.submitted = Instant::now();
                }
                waiting.push(pending);
                continue;
            }
            let presented = done.commit == pending.commit
                && self.import_scene_output(&worker, &pending, done.output);
            any_presented |= presented;
            self.scene_results.push(crate::SceneCompletion {
                surface_id: pending.surface_id,
                presented,
            });
        }
        waiting.append(&mut self.scene_pending);
        self.scene_pending = waiting;
        if any_presented {
            let _ = self.flush_requests();
        }
        if self.gpu.ready().is_none() {
            self.gpu_unavailable_fails_pending();
        }
    }

    fn import_scene_output(
        &mut self,
        worker: &SceneRenderThread<GpuSceneRenderer>,
        pending: &PendingScene,
        output: Result<GpuSceneOutput, mesh_core_render::gpu::scene::GpuSceneError>,
    ) -> bool {
        use mesh_core_render::gpu::scene::GpuSceneError;
        let surface_id = pending.surface_id.as_str();
        let state = &mut self.state;
        let Some(entry) = state.surfaces.get_mut(surface_id) else {
            return false;
        };
        let (logical_w, logical_h) = pending.logical_size;
        let scale = pending.scale.factor();
        let output = match output {
            Ok(output) => output,
            Err(GpuSceneError::BuffersBusy) => {
                entry.mark_buffer_backpressured();
                return false;
            }
            Err(error) => {
                self.gpu_fault(scene_error_fault(&error), &error.to_string());
                return false;
            }
        };
        let qh = state.qh.clone();
        let (physical_w, physical_h) = (output.rendered_width, output.rendered_height);
        let mut device_damage: SmallVec<[DamageRect; MAX_PROTOCOL_DAMAGE_RECTS]> =
            mesh_core_render::DeviceDamage::from_logical(
                &pending.damage,
                scale,
                physical_w,
                physical_h,
            )
            .rects()
            .iter()
            .copied()
            .collect();
        if device_damage.is_empty() {
            device_damage.push(full_damage(physical_w, physical_h));
        }
        let prepared = match entry.copy_into_dmabuf_buffer(&mut state.dmabuf, &qh, output) {
            Ok(Some((index, copied))) => (BufferSlot::Dmabuf(index), copied),
            Ok(None) => return false,
            Err(error) => {
                self.gpu_fault(GpuFault::Device, &error.to_string());
                return false;
            }
        };
        match self.commit_prepared(
            surface_id,
            prepared.0,
            &prepared.1,
            (logical_w, logical_h),
            (physical_w, physical_h),
            scale,
            &device_damage,
            pending.submitted_at,
            pending.origins.clone(),
        ) {
            Ok(PresentStatus::Presented) => {
                worker.acknowledge_presented(pending.scene, pending.commit);
                self.gpu.health.record_presented(Instant::now());
                true
            }
            Ok(_) => false,
            Err(error) => {
                tracing::warn!("gpu present: committing surface '{surface_id}' failed: {error}");
                false
            }
        }
    }
}

#[test]
#[ignore = "requires a live compositor with GPU dmabuf import"]
fn reopened_scene_reuses_the_wayland_import_for_its_texture() {
    let mut backend = WaylandSurfaceBackend::new().unwrap();
    let worker = backend
        .gpu
        .worker(&backend.state.dmabuf)
        .expect("GPU scene worker")
        .clone();
    let mut first = None;
    for _ in 0..3 {
        let mut canvas = backend.allocate_scene_canvas(56, 48).unwrap();
        let key = canvas.surface;
        let mut plan = mesh_core_render::RetainedDisplayList::default()
            .frame_paint_plan()
            .clone();
        plan.inputs.surface_size = Some((56, 48));
        canvas.begin(&plan);
        canvas.session().with_canvas(|canvas| {
            canvas.clear(skia_safe::Color::TRANSPARENT);
        });
        let commit = worker
            .submit(
                canvas
                    .snapshot(mesh_core_render::FractionalScale::identity())
                    .unwrap(),
            )
            .unwrap();
        let output = worker
            .wait_completed(key, Duration::from_secs(10))
            .unwrap()
            .output
            .unwrap();
        let target = output.target;
        let qh = backend.event_queue.handle();
        let mut ring = DmabufRing::default();
        let (index, _) = ring
            .prepare(
                &mut backend.state.dmabuf,
                &qh,
                &mut SurfaceGenerations::new(1),
                output,
            )
            .unwrap()
            .unwrap();
        backend.event_queue.roundtrip(&mut backend.state).unwrap();
        let identity = (target, ring.slot(index).buffer().id());
        if let Some(first) = &first {
            assert_eq!(first, &identity);
        } else {
            first = Some(identity);
        }
        assert!(worker.acknowledge_presented(key, commit));
        ring.retire(&mut backend.state.dmabuf);
        drop(canvas);
    }
}

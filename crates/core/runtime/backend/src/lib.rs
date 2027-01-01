mod observe;

use mesh_core_capability::CapabilitySet;
pub use mesh_core_runtime::BackendIdentity;
use mesh_core_scripting::{
    BackendCommandRun, BackendScriptContext, BackendScriptError, BackendState, StreamEvent,
    StreamEventKind, StreamHandle,
};
pub use mesh_core_scripting::ServiceObservation;
use mesh_core_scripting::backend::IdleInhibition;
pub use mesh_core_scripting::backend::{BackendStorage, BackendStorageSession};
pub use observe::ServiceInbox;
use serde_json::Value as JsonValue;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// Consecutive failures of one callback kind (poll or stream) after which the
/// provider stops. A single failure is reported but never terminal.
const MAX_CONSECUTIVE_CALLBACK_FAILURES: u32 = 3;
const MIN_POLL_INTERVAL_MS: u64 = 50;
const MAX_COMMAND_BATCH: usize = 64;
pub const BACKEND_COMMAND_QUEUE_CAPACITY: usize = 128;
pub const BACKEND_EVENT_QUEUE_CAPACITY: usize = 256;
pub const MAX_COMMAND_PAYLOAD_BYTES: usize = mesh_core_runtime::DEFAULT_JSON_MAX_BYTES;
pub const MAX_COMMAND_JSON_DEPTH: usize = mesh_core_runtime::DEFAULT_JSON_MAX_DEPTH;

static NEXT_CALL_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_RUNTIME_GENERATION: AtomicU64 = AtomicU64::new(1);

pub fn next_runtime_generation() -> u64 {
    NEXT_RUNTIME_GENERATION.fetch_add(1, Ordering::Relaxed)
}

fn backend_identity(
    identity_handle: &std::sync::Arc<std::sync::RwLock<mesh_core_runtime::BackendIdentity>>,
) -> mesh_core_runtime::BackendIdentity {
    *identity_handle
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Correlates one service invocation with every transport hop and its terminal
/// result. Zero is reserved for test-created commands that do not originate
/// at the shell dispatcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CallId(u64);

impl CallId {
    pub const fn from_raw(value: u64) -> Self {
        Self(value)
    }

    pub fn next() -> Self {
        Self(NEXT_CALL_ID.fetch_add(1, Ordering::Relaxed))
    }

    pub const fn raw(self) -> u64 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendCommandOutcome {
    Completed,
    Failed,
    Superseded,
    TimedOut,
    Cancelled,
    StaleGeneration,
    StaleProviderEpoch,
    QueueFull,
}

impl BackendCommandOutcome {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Superseded => "superseded",
            Self::TimedOut => "timed_out",
            Self::Cancelled => "cancelled",
            Self::StaleGeneration => "stale_generation",
            Self::StaleProviderEpoch => "stale_provider_epoch",
            Self::QueueFull => "queue_full",
        }
    }
}

#[derive(Debug)]
struct CallControl {
    deadline: Instant,
    cancelled: bool,
    generation: u64,
    identity: mesh_core_runtime::BackendIdentity,
    /// Wakes the backend loop when a suspended handler is cancelled.
    waker: Option<Arc<tokio::sync::Notify>>,
}

fn call_controls() -> &'static Mutex<HashMap<CallId, CallControl>> {
    static CONTROLS: OnceLock<Mutex<HashMap<CallId, CallControl>>> = OnceLock::new();
    CONTROLS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Register a bounded execution window for a shell-admitted call.
pub fn register_call(call_id: CallId, timeout: Duration) {
    register_call_for_generation(call_id, timeout, 0);
}

pub fn register_call_for_generation(call_id: CallId, timeout: Duration, generation: u64) {
    register_call_for_generation_and_identity(
        call_id,
        timeout,
        generation,
        mesh_core_runtime::BackendIdentity::default(),
    );
}

pub fn register_call_for_generation_and_identity(
    call_id: CallId,
    timeout: Duration,
    generation: u64,
    identity: mesh_core_runtime::BackendIdentity,
) {
    call_controls().lock().unwrap().insert(
        call_id,
        CallControl {
            deadline: Instant::now() + timeout,
            cancelled: false,
            generation,
            identity,
            waker: None,
        },
    );
}

fn call_generation(call_id: CallId, fallback: u64) -> u64 {
    call_controls()
        .lock()
        .unwrap()
        .get(&call_id)
        .map(|control| control.generation)
        .filter(|generation| *generation != 0)
        .unwrap_or(fallback)
}

fn call_identity(
    call_id: CallId,
    fallback: mesh_core_runtime::BackendIdentity,
) -> mesh_core_runtime::BackendIdentity {
    call_controls()
        .lock()
        .unwrap()
        .get(&call_id)
        .map(|control| control.identity)
        .filter(|identity| *identity != mesh_core_runtime::BackendIdentity::default())
        .unwrap_or(fallback)
}

/// Cancel a call. Queued calls observe this flag before entering the
/// handler; a handler suspended on a host operation is dropped at its next
/// wakeup. A handler running synchronously cannot be interrupted. Every
/// cancelled call still produces a terminal result.
pub fn cancel_call(call_id: CallId) -> bool {
    let mut controls = call_controls().lock().unwrap();
    let Some(control) = controls.get_mut(&call_id) else {
        return false;
    };
    control.cancelled = true;
    if let Some(waker) = &control.waker {
        waker.notify_one();
    }
    true
}

/// Route a later [`cancel_call`] of a suspended handler to `waker`.
fn watch_suspended_call(call_id: CallId, waker: &Arc<tokio::sync::Notify>) {
    if let Some(control) = call_controls().lock().unwrap().get_mut(&call_id) {
        control.waker = Some(Arc::clone(waker));
    }
}

fn call_cancelled(call_id: CallId) -> bool {
    call_controls()
        .lock()
        .unwrap()
        .get(&call_id)
        .is_some_and(|control| control.cancelled)
}

fn take_pre_execution_outcome(call_id: CallId) -> Option<BackendCommandOutcome> {
    let mut controls = call_controls().lock().unwrap();
    let control = controls.get(&call_id)?;
    let outcome = if control.cancelled {
        Some(BackendCommandOutcome::Cancelled)
    } else if Instant::now() >= control.deadline {
        Some(BackendCommandOutcome::TimedOut)
    } else {
        None
    };
    if outcome.is_some() {
        controls.remove(&call_id);
    }
    outcome
}

/// Release call-control state after a terminal result has been emitted.
pub fn finish_call(call_id: CallId) {
    call_controls().lock().unwrap().remove(&call_id);
}

#[derive(Debug, Clone)]
pub struct BackendServiceCommand {
    pub call_id: CallId,
    pub command: String,
    pub payload: serde_json::Value,
    /// When true, this command is an idempotent setter — if the receiver
    /// finds queued duplicates for the same command target, only the latest
    /// payload for that target is executed. The dispatcher sets this from the
    /// interface contract.
    pub coalesce: bool,
}

pub fn validate_command_payload(payload: &serde_json::Value) -> Result<(), String> {
    mesh_core_runtime::validate_json(
        payload,
        MAX_COMMAND_PAYLOAD_BYTES,
        MAX_COMMAND_JSON_DEPTH,
        "command payload",
    )
    .map(|_| ())
}

fn coalescing_key(
    msg: &BackendServiceCommand,
    registry: Option<&mesh_core_scripting::BackendCommandRegistry>,
) -> Option<String> {
    if !msg.coalesce {
        return None;
    }
    let policy = registry
        .and_then(|registry| registry.command(&msg.command))
        .map(|spec| spec.coalesce.clone())
        .unwrap_or_else(|| true.into());
    let key = policy.payload_key(&msg.payload)?;
    Some(format!(
        "{}:{:?}:{}",
        msg.command,
        call_identity(msg.call_id, mesh_core_runtime::BackendIdentity::default()),
        key,
    ))
}

/// Drain pending commands from the queue, then drop earlier instances of any
/// command marked `coalesce` when a later command with the same target key is
/// also present.
/// Non-coalescable commands and commands that appear only once pass through
/// unchanged, preserving original order.
fn coalesce_command_batch(
    batch: Vec<BackendServiceCommand>,
    latest_index: &mut HashMap<String, usize>,
    registry: Option<&mesh_core_scripting::BackendCommandRegistry>,
) -> Vec<BackendServiceCommand> {
    if batch.len() < 2 {
        return batch;
    }
    latest_index.clear();
    for (index, msg) in batch.iter().enumerate() {
        if let Some(key) = coalescing_key(msg, registry) {
            latest_index.insert(key, index);
        }
    }
    if latest_index.is_empty() {
        return batch;
    }
    batch
        .into_iter()
        .enumerate()
        .filter(|(index, msg)| {
            coalescing_key(msg, registry)
                .is_none_or(|key| latest_index.get(&key).copied() == Some(*index))
        })
        .map(|(_, msg)| msg)
        .collect()
}

#[derive(Debug, Clone)]
pub struct BackendServiceUpdate {
    pub service: Arc<str>,
    pub source_module: Arc<str>,
    pub payload: serde_json::Value,
    pub identity: mesh_core_runtime::BackendIdentity,
}

#[derive(Debug, Clone)]
pub struct BackendCommandResult {
    pub call_id: CallId,
    pub service: Arc<str>,
    pub source_module: Arc<str>,
    pub command: String,
    pub result: serde_json::Value,
    pub outcome: BackendCommandOutcome,
    pub generation: u64,
    pub identity: mesh_core_runtime::BackendIdentity,
}

#[derive(Debug, Clone)]
pub struct BackendInterfaceEvent {
    pub service: Arc<str>,
    pub source_module: Arc<str>,
    pub name: String,
    pub payload: serde_json::Value,
    pub generation: u64,
    pub identity: mesh_core_runtime::BackendIdentity,
}

#[derive(Debug, Clone)]
pub enum BackendServiceEvent {
    Started {
        service: Arc<str>,
        source_module: Arc<str>,
        identity: mesh_core_runtime::BackendIdentity,
    },
    Update(BackendServiceUpdate),
    InitFailed {
        service: Arc<str>,
        source_module: Arc<str>,
        message: String,
        identity: mesh_core_runtime::BackendIdentity,
    },
    /// A poll or stream callback failed; the provider keeps running until
    /// `MAX_CONSECUTIVE_CALLBACK_FAILURES` failures in a row.
    CallbackFailed {
        service: Arc<str>,
        source_module: Arc<str>,
        stage: String,
        count: u32,
        message: String,
        identity: mesh_core_runtime::BackendIdentity,
    },
    Failed {
        service: Arc<str>,
        source_module: Arc<str>,
        stage: String,
        message: String,
        identity: mesh_core_runtime::BackendIdentity,
    },
    CommandResult(BackendCommandResult),
    InterfaceEvent(BackendInterfaceEvent),
    Stopped {
        service: Arc<str>,
        source_module: Arc<str>,
        identity: mesh_core_runtime::BackendIdentity,
    },
}

#[derive(Debug, Clone)]
enum BackendEventSender {
    Unbounded(mpsc::UnboundedSender<BackendServiceEvent>),
    Bounded(mpsc::Sender<BackendServiceEvent>),
}

impl BackendEventSender {
    /// Send one event, waiting for queue space on a bounded channel. Fails
    /// only when the shell has dropped the receiver: a full queue applies
    /// backpressure to the provider instead of looking like a dead shell.
    async fn send(&self, event: BackendServiceEvent) -> Result<(), ()> {
        match self {
            Self::Unbounded(sender) => sender.send(event).map_err(|_| ()),
            Self::Bounded(sender) => sender.send(event).await.map_err(|_| ()),
        }
    }

    /// Send from a synchronous path. A full bounded queue hands the event
    /// to a task that waits for space, so it is still delivered.
    fn send_detached(&self, event: BackendServiceEvent) {
        match self {
            Self::Unbounded(sender) => {
                let _ = sender.send(event);
            }
            Self::Bounded(sender) => {
                if let Err(mpsc::error::TrySendError::Full(event)) = sender.try_send(event)
                    && let Ok(runtime) = tokio::runtime::Handle::try_current()
                {
                    let sender = sender.clone();
                    runtime.spawn(async move {
                        let _ = sender.send(event).await;
                    });
                }
            }
        }
    }
}

/// Run a backend module script and publish service updates.
///
/// Core owns module discovery and channel wiring; this crate owns the Luau
/// backend execution loop and polling/command dispatch policy.
pub async fn spawn_backend_service(
    module_id: String,
    service_name: String,
    capabilities: CapabilitySet,
    settings: JsonValue,
    script_source: String,
    tx: mpsc::UnboundedSender<BackendServiceEvent>,
    cmd_rx: mpsc::UnboundedReceiver<BackendServiceCommand>,
) {
    spawn_backend_service_inner(
        module_id,
        service_name,
        capabilities,
        settings.into(),
        script_source,
        None,
        BackendEventSender::Unbounded(tx),
        CommandSource::Unbounded(cmd_rx).into(),
        None,
        None,
        0,
        mesh_core_runtime::BackendIdentity::default(),
        std::sync::Arc::new(std::sync::RwLock::new(
            mesh_core_runtime::BackendIdentity::default(),
        )),
        None,
        None,
        None,
        None,
    )
    .await;
}

/// Production backend entrypoint. Command ingress is bounded and the
/// interface contract is installed before untrusted script code can receive
/// a command.
pub async fn spawn_backend_service_bounded(
    module_id: String,
    service_name: String,
    capabilities: CapabilitySet,
    settings: JsonValue,
    script_source: String,
    tx: mpsc::UnboundedSender<BackendServiceEvent>,
    cmd_rx: mpsc::Receiver<BackendServiceCommand>,
    command_registry: Option<mesh_core_scripting::BackendCommandRegistry>,
    generation: u64,
) {
    spawn_backend_service_bounded_with_events(
        module_id,
        service_name,
        capabilities,
        settings,
        script_source,
        tx,
        cmd_rx,
        command_registry,
        None,
        generation,
    )
    .await;
}

/// Production backend entrypoint with the immutable provider-owned event
/// registry installed before untrusted script code can run.
pub async fn spawn_backend_service_bounded_with_events(
    module_id: String,
    service_name: String,
    capabilities: CapabilitySet,
    settings: JsonValue,
    script_source: String,
    tx: mpsc::UnboundedSender<BackendServiceEvent>,
    cmd_rx: mpsc::Receiver<BackendServiceCommand>,
    command_registry: Option<mesh_core_scripting::BackendCommandRegistry>,
    event_registry: Option<mesh_core_scripting::BackendEventRegistry>,
    generation: u64,
) {
    spawn_backend_service_inner(
        module_id,
        service_name,
        capabilities,
        settings.into(),
        script_source,
        None,
        BackendEventSender::Unbounded(tx),
        CommandSource::Bounded(cmd_rx).into(),
        command_registry,
        event_registry,
        generation,
        mesh_core_runtime::BackendIdentity::default(),
        std::sync::Arc::new(std::sync::RwLock::new(
            mesh_core_runtime::BackendIdentity::default(),
        )),
        None,
        None,
        None,
        None,
    )
    .await;
}

/// Production backend entrypoint with bounded command and event ingress.
/// A full downstream event queue is an explicit overload boundary rather
/// than a reason to retain unbounded provider output in memory.
pub async fn spawn_backend_service_bounded_with_events_and_queue(
    module_id: String,
    service_name: String,
    capabilities: CapabilitySet,
    settings: JsonValue,
    script_source: String,
    tx: mpsc::Sender<BackendServiceEvent>,
    cmd_rx: mpsc::Receiver<BackendServiceCommand>,
    command_registry: Option<mesh_core_scripting::BackendCommandRegistry>,
    event_registry: Option<mesh_core_scripting::BackendEventRegistry>,
    generation: u64,
) {
    spawn_backend_service_bounded_with_events_and_queue_with_identity(
        module_id,
        service_name,
        capabilities,
        settings,
        script_source,
        tx,
        cmd_rx,
        command_registry,
        event_registry,
        generation,
        mesh_core_runtime::BackendIdentity::default(),
        std::sync::Arc::new(std::sync::RwLock::new(
            mesh_core_runtime::BackendIdentity::default(),
        )),
    )
    .await;
}

/// Configuration supplied to a provider generation.
pub enum BackendSettings {
    Fixed(JsonValue),
    Live(tokio::sync::watch::Receiver<JsonValue>),
}

impl From<JsonValue> for BackendSettings {
    fn from(value: JsonValue) -> Self {
        Self::Fixed(value)
    }
}

/// Production backend entrypoint with a shared activation/provider identity.
/// The shell updates the handle when an unchanged provider is retained across
/// activation generations; queued output remains tagged with the identity it
/// had when it was produced.
pub async fn spawn_backend_service_bounded_with_events_and_queue_with_identity(
    module_id: String,
    service_name: String,
    capabilities: CapabilitySet,
    settings: impl Into<BackendSettings>,
    script_source: String,
    tx: mpsc::Sender<BackendServiceEvent>,
    cmd_rx: mpsc::Receiver<BackendServiceCommand>,
    command_registry: Option<mesh_core_scripting::BackendCommandRegistry>,
    event_registry: Option<mesh_core_scripting::BackendEventRegistry>,
    generation: u64,
    identity: mesh_core_runtime::BackendIdentity,
    identity_handle: std::sync::Arc<std::sync::RwLock<mesh_core_runtime::BackendIdentity>>,
) {
    spawn_backend_service_with_demand(
        module_id,
        service_name,
        capabilities,
        settings,
        script_source,
        None,
        tx,
        cmd_rx,
        command_registry,
        event_registry,
        generation,
        identity,
        identity_handle,
        None,
        None,
        None,
        None,
    )
    .await;
}

/// [`spawn_backend_service_bounded_with_events_and_queue_with_identity`] for a
/// provider that declared `demand: "consumers"`. `demand` carries whether the
/// interface has consumers: while it is `false` the poll tick is suspended,
/// and each change calls `on_demand(self, active)`; a rise also refreshes at
/// once. `None` keeps the provider polling unconditionally. `observed` queues
/// the other interfaces the provider observes for `on_service_event`.
/// `idle_inhibition` is scoped to this provider generation and compositor.
pub async fn spawn_backend_service_with_demand(
    module_id: String,
    service_name: String,
    capabilities: CapabilitySet,
    settings: impl Into<BackendSettings>,
    script_source: String,
    script_name: Option<String>,
    tx: mpsc::Sender<BackendServiceEvent>,
    cmd_rx: mpsc::Receiver<BackendServiceCommand>,
    command_registry: Option<mesh_core_scripting::BackendCommandRegistry>,
    event_registry: Option<mesh_core_scripting::BackendEventRegistry>,
    generation: u64,
    identity: mesh_core_runtime::BackendIdentity,
    identity_handle: std::sync::Arc<std::sync::RwLock<mesh_core_runtime::BackendIdentity>>,
    demand: Option<tokio::sync::watch::Receiver<bool>>,
    observed: Option<ServiceInbox>,
    idle_inhibition: Option<Arc<IdleInhibition>>,
    storage_session: Option<BackendStorageSession>,
) {
    spawn_backend_service_inner(
        module_id,
        service_name,
        capabilities,
        settings.into(),
        script_source,
        script_name,
        BackendEventSender::Bounded(tx),
        CommandSource::Bounded(cmd_rx).into(),
        command_registry,
        event_registry,
        generation,
        identity,
        identity_handle,
        demand,
        observed,
        idle_inhibition,
        storage_session,
    )
    .await;
}

struct CommandReceiver {
    source: CommandSource,
    /// Commands received while `start(self)` was suspended.
    queued: VecDeque<BackendServiceCommand>,
}

enum CommandSource {
    Bounded(mpsc::Receiver<BackendServiceCommand>),
    Unbounded(mpsc::UnboundedReceiver<BackendServiceCommand>),
}

impl From<CommandSource> for CommandReceiver {
    fn from(source: CommandSource) -> Self {
        Self {
            source,
            queued: VecDeque::new(),
        }
    }
}

impl CommandReceiver {
    async fn recv(&mut self) -> Option<BackendServiceCommand> {
        if let Some(command) = self.queued.pop_front() {
            return Some(command);
        }
        self.source.recv().await
    }

    fn try_recv(&mut self) -> Option<BackendServiceCommand> {
        self.queued.pop_front().or_else(|| match &mut self.source {
            CommandSource::Bounded(receiver) => receiver.try_recv().ok(),
            CommandSource::Unbounded(receiver) => receiver.try_recv().ok(),
        })
    }

    /// Resolves once the shell has retired this runtime, keeping the commands
    /// that arrive until then in order.
    async fn closed(&mut self) {
        while self.queued.len() < BACKEND_COMMAND_QUEUE_CAPACITY {
            match self.source.recv().await {
                Some(command) => self.queued.push_back(command),
                None => return,
            }
        }
        std::future::pending().await
    }
}

impl CommandSource {
    async fn recv(&mut self) -> Option<BackendServiceCommand> {
        match self {
            Self::Bounded(receiver) => receiver.recv().await,
            Self::Unbounded(receiver) => receiver.recv().await,
        }
    }
}

async fn spawn_backend_service_inner(
    module_id: String,
    service_name: String,
    capabilities: CapabilitySet,
    settings: BackendSettings,
    script_source: String,
    script_name: Option<String>,
    tx: BackendEventSender,
    cmd_rx: CommandReceiver,
    command_registry: Option<mesh_core_scripting::BackendCommandRegistry>,
    event_registry: Option<mesh_core_scripting::BackendEventRegistry>,
    generation: u64,
    identity: mesh_core_runtime::BackendIdentity,
    identity_handle: std::sync::Arc<std::sync::RwLock<mesh_core_runtime::BackendIdentity>>,
    demand: Option<tokio::sync::watch::Receiver<bool>>,
    observed: Option<ServiceInbox>,
    idle_inhibition: Option<Arc<IdleInhibition>>,
    storage_session: Option<BackendStorageSession>,
) {
    let module_id: Arc<str> = Arc::from(module_id);
    let service_name: Arc<str> = Arc::from(service_name);
    // Declare the guard before the context so a cancellation or panic drops
    // the context's Rust-owned resources before publishing the terminal
    // lifecycle record.
    let mut lifecycle = BackendLifecycleGuard::new(
        Arc::clone(&service_name),
        Arc::clone(&module_id),
        tx.clone(),
        identity_handle.clone(),
    );
    let settings = match settings {
        BackendSettings::Fixed(value) => tokio::sync::watch::channel(value).1,
        BackendSettings::Live(receiver) => receiver,
    };
    let mut ctx = BackendScriptContext::new_with_storage_session(
        module_id.as_ref(),
        settings.clone(),
        capabilities,
        storage_session,
    );
    if let Some(name) = script_name {
        ctx.set_script_name(name);
    }
    ctx.set_generation(generation);
    if let Some(request) = idle_inhibition {
        ctx.set_idle_inhibition(request);
    }
    ctx.set_backend_identity_handle(identity_handle.clone());
    *identity_handle
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = identity;
    if let Some(registry) = command_registry {
        ctx.set_command_registry(registry);
    }
    if let Some(registry) = event_registry {
        ctx.set_event_registry(registry);
    }
    run_backend_service(
        &mut ctx,
        module_id,
        service_name,
        script_source,
        tx,
        cmd_rx,
        settings,
        generation,
        identity_handle,
        demand,
        observed,
    )
    .await;
    lifecycle.finish(&mut ctx).await;
}

struct BackendLifecycleGuard {
    service: Arc<str>,
    source_module: Arc<str>,
    tx: BackendEventSender,
    identity_handle: std::sync::Arc<std::sync::RwLock<mesh_core_runtime::BackendIdentity>>,
    terminal_sent: bool,
}

impl BackendLifecycleGuard {
    fn new(
        service: Arc<str>,
        source_module: Arc<str>,
        tx: BackendEventSender,
        identity_handle: std::sync::Arc<std::sync::RwLock<mesh_core_runtime::BackendIdentity>>,
    ) -> Self {
        Self {
            service,
            source_module,
            tx,
            identity_handle,
            terminal_sent: false,
        }
    }

    async fn finish(&mut self, ctx: &mut BackendScriptContext) {
        if let Err(err) = ctx.call_stop_async().await {
            let _ = self
                .tx
                .send(BackendServiceEvent::Failed {
                    service: Arc::clone(&self.service),
                    source_module: Arc::clone(&self.source_module),
                    stage: "stop".to_string(),
                    message: err.to_string(),
                    identity: backend_identity(&self.identity_handle),
                })
                .await;
        }
        for problem in ctx.drain_storage_diagnostics() {
            tracing::warn!("{} storage: {problem}", self.source_module);
        }
        ctx.shutdown_exec();
        ctx.shutdown_streams().await;
        if !self.terminal_sent {
            self.terminal_sent = true;
            let _ = self.tx.send(self.terminal_event()).await;
        }
    }

    fn terminal_event(&self) -> BackendServiceEvent {
        BackendServiceEvent::Stopped {
            service: Arc::clone(&self.service),
            source_module: Arc::clone(&self.source_module),
            identity: backend_identity(&self.identity_handle),
        }
    }

    /// The terminal record for paths that cannot await, such as `Drop` on
    /// panic or cancellation.
    fn send_terminal(&mut self) {
        if self.terminal_sent {
            return;
        }
        self.terminal_sent = true;
        self.tx.send_detached(self.terminal_event());
    }
}

impl Drop for BackendLifecycleGuard {
    fn drop(&mut self) {
        // The context Drop implementation handles synchronous resource
        // cleanup when this is a panic or task cancellation path. Sending the
        // terminal record here makes those paths lifecycle-visible too.
        self.send_terminal();
    }
}

async fn run_backend_service(
    ctx: &mut BackendScriptContext,
    module_id: Arc<str>,
    service_name: Arc<str>,
    script_source: String,
    tx: BackendEventSender,
    mut cmd_rx: CommandReceiver,
    mut settings: tokio::sync::watch::Receiver<JsonValue>,
    generation: u64,
    identity_handle: std::sync::Arc<std::sync::RwLock<mesh_core_runtime::BackendIdentity>>,
    mut demand: Option<tokio::sync::watch::Receiver<bool>>,
    observed: Option<ServiceInbox>,
) {
    // `start(self)` already reads the demand the provider starts under.
    let mut has_consumers = demand
        .as_mut()
        .is_none_or(|demand| *demand.borrow_and_update());
    ctx.set_has_consumers(has_consumers);
    if let Err(e) = ctx.load_script(&script_source) {
        tracing::error!("{} failed to load backend script: {e}", module_id.as_ref());
        let _ = tx
            .send(BackendServiceEvent::Failed {
                service: service_name,
                source_module: module_id,
                stage: "load".to_string(),
                message: e.to_string(),
                identity: backend_identity(&identity_handle),
            })
            .await;
        return;
    }
    let task_wakeup = ctx.task_wakeup();
    let mut init_payload = match ctx.call_init() {
        Ok(payload) => payload,
        Err(e) => {
            tracing::error!(
                "{} failed to initialize backend script: {e}",
                module_id.as_ref()
            );
            let _ = tx
                .send(BackendServiceEvent::InitFailed {
                    service: service_name,
                    source_module: module_id,
                    message: e.to_string(),
                    identity: backend_identity(&identity_handle),
                })
                .await;
            return;
        }
    };

    // A `start(self)` that suspended on a host operation finishes before the
    // provider is ready; commands stay queued until then. A provider retired
    // meanwhile stops without waiting for that operation.
    while ctx.start_pending() {
        tokio::select! {
            _ = task_ready(&task_wakeup, ctx.next_task_deadline()) => {}
            _ = cmd_rx.closed() => return,
        }
        let run = ctx.run_due_tasks(std::time::Instant::now());
        for error in run.errors {
            if !send_task_failure(&tx, &service_name, &module_id, error, &identity_handle).await {
                return;
            }
        }
        if run.state.is_some() {
            init_payload = run.state;
        }
        if let Some(Err(e)) = run.start {
            let _ = tx
                .send(BackendServiceEvent::InitFailed {
                    service: service_name,
                    source_module: module_id,
                    message: e.to_string(),
                    identity: backend_identity(&identity_handle),
                })
                .await;
            return;
        }
    }

    let mut interval_ms = bounded_poll_interval_ms(&ctx);
    let mut tick = make_interval(interval_ms, false);
    let mut last_state_fingerprint: Option<u64> = None;
    let mut consecutive_poll_failures = 0;
    let mut consecutive_stream_failures = 0;
    let stream_state = ctx.stream_state();
    let mut suspended_commands: HashMap<u64, SuspendedCommand> = HashMap::new();
    let mut coalesced_command_index = HashMap::new();
    let poll_enabled = ctx.has_poll_handler();
    let mut watch_settings = poll_enabled;
    let mut refresh_requested = false;
    let mut watch_demand = demand.is_some();

    if let Some(payload) = init_payload {
        // The shell validates and stages this snapshot before treating the
        // following lifecycle record as provider readiness. Keep the update
        // and readiness records ordered on the backend channel so consumers
        // cannot observe a provider as ready before its initial state.
        if !publish_changed_update(
            &tx,
            &service_name,
            &module_id,
            &mut last_state_fingerprint,
            payload,
            &identity_handle,
        )
        .await
        {
            return;
        }
    }
    if tx
        .send(BackendServiceEvent::Started {
            service: service_name.clone(),
            source_module: module_id.clone(),
            identity: backend_identity(&identity_handle),
        })
        .await
        .is_err()
    {
        return;
    }
    if !publish_script_events(
        &tx,
        &service_name,
        &module_id,
        ctx.drain_events(),
        &identity_handle,
    )
    .await
    {
        return;
    }

    let mut storage_activation = ctx.storage_activation();
    loop {
        if let Some(activation) = storage_activation.as_mut() {
            // A stateful provider can need a poll for its initial snapshot.
            // Once it has published one, defer further work until the shell
            // chooses this runtime or discards the candidate.
            if last_state_fingerprint.is_some()
                && activation.wait_for(|ready| *ready).await.is_err()
            {
                return;
            }
            if *activation.borrow() {
                ctx.finish_storage_handoff().await;
                storage_activation = None;
            }
        }
        let task_deadline = ctx.next_task_deadline();
        let storage_deadline = ctx.flush_storage_when_due(std::time::Instant::now());
        for problem in ctx.drain_storage_diagnostics() {
            tracing::warn!("{} storage: {problem}", module_id.as_ref());
        }
        tokio::select! {
            result = async { storage_activation.as_mut().unwrap().changed().await },
                if storage_activation.is_some() => {
                if result.is_err() {
                    return;
                }
            }
            _ = tokio::time::sleep_until(
                storage_deadline.unwrap_or_else(std::time::Instant::now).into()
            ), if storage_deadline.is_some() => {}
            result = settings.changed(), if watch_settings => {
                if result.is_ok() {
                    refresh_requested = true;
                } else {
                    watch_settings = false;
                }
            }
            _ = task_ready(&task_wakeup, task_deadline) => {
                let cancelled: Vec<u64> = suspended_commands
                    .iter()
                    .filter(|(_, pending)| call_cancelled(pending.call_id))
                    .map(|(task, _)| *task)
                    .collect();
                for task in cancelled {
                    ctx.cancel_task(task);
                    let pending = suspended_commands.remove(&task).expect("listed above");
                    if !send_command_result(&tx, &service_name, &module_id, pending, BackendCommandOutcome::Cancelled, serde_json::json!({
                        "ok": false,
                        "status": "cancelled",
                        "error": "cancelled",
                    })).await { return; }
                }
                let run = ctx.run_due_tasks(std::time::Instant::now());
                for error in run.errors {
                    if !send_task_failure(&tx, &service_name, &module_id, error, &identity_handle).await { return; }
                }
                let mut stop = false;
                for poll in run.polls {
                    if let Err(err) = poll {
                        if !record_poll_failure(&tx, &service_name, &module_id, err, &mut consecutive_poll_failures, &identity_handle).await {
                            stop = true;
                        }
                    } else {
                        consecutive_poll_failures = 0;
                    }
                }
                for result in run.streams {
                    if !publish_stream_callback_result(
                        result.map(|_| None), &tx, &service_name, &module_id,
                        &mut last_state_fingerprint, ctx, &mut interval_ms,
                        &mut tick, &identity_handle, &mut consecutive_stream_failures,
                    ).await { stop = true; }
                }
                for error in run.demand.into_iter().filter_map(Result::err) {
                    if !send_hook_failure(&tx, &service_name, &module_id, "demand", error, &identity_handle).await { return; }
                }
                for error in run.observations.into_iter().filter_map(Result::err) {
                    if !send_hook_failure(&tx, &service_name, &module_id, "observe", error, &identity_handle).await { return; }
                }
                for (task, outcome) in run.commands {
                    let Some(pending) = suspended_commands.remove(&task) else { continue };
                    let (outcome, result) = match outcome {
                        Ok(outcome) => (terminal_outcome(&outcome), outcome.result),
                        Err(err) => (BackendCommandOutcome::Failed, serde_json::json!({
                            "ok": false,
                            "status": "failed",
                            "error": err.to_string(),
                        })),
                    };
                    if !send_command_result(&tx, &service_name, &module_id, pending, outcome, result).await { return; }
                }
                refresh_interval(&ctx, &mut interval_ms, &mut tick);
                if let Some(payload) = run.state {
                    if !publish_changed_update(&tx, &service_name, &module_id, &mut last_state_fingerprint, payload, &identity_handle).await { break; }
                }
                if !publish_script_events(&tx, &service_name, &module_id, ctx.drain_events(), &identity_handle).await { break; }
                if stop { break; }
            }
            changed = demand_changed(&mut demand), if watch_demand => {
                let Ok(()) = changed else {
                    // The shell dropped the channel; keep the last value.
                    watch_demand = false;
                    continue;
                };
                let active = demand.as_mut().is_some_and(|demand| *demand.borrow_and_update());
                if active == has_consumers {
                    continue;
                }
                has_consumers = active;
                ctx.set_has_consumers(active);
                // A consumer arriving sees fresh state on the next poll, which
                // runs after the hook so it can reopen its sources first.
                if active && poll_enabled {
                    refresh_requested = true;
                }
                match ctx.run_demand_hook(active) {
                    Ok(state) => {
                        if let Some(payload) = state {
                            if !publish_changed_update(&tx, &service_name, &module_id, &mut last_state_fingerprint, payload, &identity_handle).await { break; }
                        }
                        if !publish_script_events(&tx, &service_name, &module_id, ctx.drain_events(), &identity_handle).await { break; }
                    }
                    Err(error) => {
                        if !send_hook_failure(&tx, &service_name, &module_id, "demand", error, &identity_handle).await { break; }
                    }
                }
                refresh_interval(&ctx, &mut interval_ms, &mut tick);
            }
            observation = next_observation(&observed),
                if observed.is_some() && !ctx.observation_in_flight() => {
                match ctx.run_service_observation(observation) {
                    Ok(state) => {
                        if let Some(payload) = state {
                            if !publish_changed_update(&tx, &service_name, &module_id, &mut last_state_fingerprint, payload, &identity_handle).await { break; }
                        }
                        if !publish_script_events(&tx, &service_name, &module_id, ctx.drain_events(), &identity_handle).await { break; }
                    }
                    Err(error) => {
                        if !send_hook_failure(&tx, &service_name, &module_id, "observe", error, &identity_handle).await { break; }
                    }
                }
                refresh_interval(&ctx, &mut interval_ms, &mut tick);
            }
            _ = stream_state.wait_for_event(), if !ctx.stream_in_flight() => {
                let typed = ctx.has_stream_event_handler();
                let events = stream_state.drain_dispatch_batch(typed);
                if !dispatch_stream_events(
                    ctx,
                    events,
                    &tx,
                    &service_name,
                    &module_id,
                    &identity_handle,
                    &mut last_state_fingerprint,
                    &mut interval_ms,
                    &mut tick,
                    &mut consecutive_stream_failures,
                ).await {
                    break;
                }
            }
            _ = wait_scheduled_refresh(ctx),
                if poll_enabled && has_consumers && !refresh_requested && !ctx.poll_in_flight() => {
                ctx.take_scheduled_refresh();
                refresh_requested = true;
            }
            // A provider without `on_poll` is purely event- and command-driven:
            // it never needs a periodic wakeup.
            // A poll suspended on a host operation finishes before the next
            // one starts. A demand-gated provider without consumers does not
            // poll; a settings change waits for the next consumer.
            _ = async { if !refresh_requested { tick.tick().await; } },
                if poll_enabled && has_consumers && (refresh_requested || ctx.poll_interval_ms() != 0) && !ctx.poll_in_flight() => {
                if refresh_requested {
                    refresh_requested = false;
                    tick.reset();
                }
                // This poll already observes any commits queued before it starts.
                settings.borrow_and_update();
                let payload = match ctx.run_poll() {
                    Ok(payload) => {
                        if !ctx.poll_in_flight() {
                            consecutive_poll_failures = 0;
                        }
                        payload
                    }
                    Err(err) => {
                        if !record_poll_failure(&tx, &service_name, &module_id, err, &mut consecutive_poll_failures, &identity_handle).await {
                            break;
                        }
                        refresh_interval(&ctx, &mut interval_ms, &mut tick);
                        continue;
                    }
                };
                refresh_interval(&ctx, &mut interval_ms, &mut tick);
                let Some(payload) = payload else {
                    if !publish_script_events(
                        &tx,
                        &service_name,
                        &module_id,
                        ctx.drain_events(),
                        &identity_handle,
                    ).await {
                        break;
                    }
                    continue;
                };
                if !publish_changed_update(
                    &tx,
                    &service_name,
                    &module_id,
                    &mut last_state_fingerprint,
                    payload,
                    &identity_handle,
                ).await {
                    break;
                }
                if !publish_script_events(
                    &tx,
                    &service_name,
                    &module_id,
                    ctx.drain_events(),
                    &identity_handle,
                ).await {
                    break;
                }
            }
            cmd = cmd_rx.recv() => {
                let Some(first) = cmd else { break };
                let mut batch = vec![first];
                while batch.len() < MAX_COMMAND_BATCH {
                    let Some(next) = cmd_rx.try_recv() else {
                        break;
                    };
                    batch.push(next);
                }
                if let Some(registry) = ctx.command_registry() {
                    for command in &mut batch {
                        command.coalesce = registry.coalesces(&command.command);
                    }
                }
                let original_batch = batch.clone();
                let batch = coalesce_command_batch(batch, &mut coalesced_command_index, ctx.command_registry());
                for superseded in original_batch.into_iter().filter(|candidate| {
                    candidate.coalesce
                        && !batch
                            .iter()
                            .any(|retained| retained.call_id == candidate.call_id)
                }) {
                    let identity = call_identity(
                        superseded.call_id,
                        backend_identity(&identity_handle),
                    );
                    finish_call(superseded.call_id);
                    if tx.send(BackendServiceEvent::CommandResult(BackendCommandResult {
                        call_id: superseded.call_id,
                        service: service_name.clone(),
                        source_module: module_id.clone(),
                        command: superseded.command,
                        result: serde_json::json!({
                            "ok": false,
                            "status": "superseded",
                            "error": "coalesced by a newer invocation",
                        }),
                        outcome: BackendCommandOutcome::Superseded,
                        generation,
                        identity,
                    })).await.is_err() {
                        return;
                    }
                }
                let mut stop = false;
                for msg in batch {
                    let call_id = msg.call_id;
                    let command = msg.command.clone();
                    let command_generation = call_generation(call_id, generation);
                    let current_identity = backend_identity(&identity_handle);
                    let command_identity = call_identity(call_id, current_identity);
                    let identity_mismatch = command_identity
                        != mesh_core_runtime::BackendIdentity::default()
                        && command_identity != current_identity;
                    let generation_mismatch = generation != 0
                        && command_generation != 0
                        && command_generation != generation;
                    let stale_outcome = if generation_mismatch
                        || command_identity.activation_generation
                            != current_identity.activation_generation
                    {
                        BackendCommandOutcome::StaleGeneration
                    } else {
                        BackendCommandOutcome::StaleProviderEpoch
                    };
                    if generation_mismatch || identity_mismatch
                    {
                        finish_call(call_id);
                        if tx
                            .send(BackendServiceEvent::CommandResult(BackendCommandResult {
                                call_id,
                                service: service_name.clone(),
                                source_module: module_id.clone(),
                                command,
                                result: serde_json::json!({
                                    "ok": false,
                                    "status": stale_outcome.as_str(),
                                    "error": "backend activation or provider epoch is no longer active",
                                }),
                                outcome: stale_outcome,
                                generation: command_generation,
                                identity: command_identity,
                            })).await
                            .is_err()
                        {
                            stop = true;
                            break;
                        }
                        continue;
                    }
                    if let Err(message) = validate_command_payload(&msg.payload) {
                        finish_call(call_id);
                        if tx
                            .send(BackendServiceEvent::CommandResult(BackendCommandResult {
                                call_id,
                                service: service_name.clone(),
                                source_module: module_id.clone(),
                                command,
                                result: serde_json::json!({
                                    "ok": false,
                                    "status": "invalid_arguments",
                                    "error": message,
                                }),
                                outcome: BackendCommandOutcome::Failed,
                                generation,
                                identity: command_identity,
                            })).await
                            .is_err()
                        {
                            stop = true;
                            break;
                        }
                        continue;
                    }
                    if let Some(outcome) = take_pre_execution_outcome(call_id) {
                        let status = outcome.as_str();
                        if tx
                            .send(BackendServiceEvent::CommandResult(BackendCommandResult {
                                call_id,
                                service: service_name.clone(),
                                source_module: module_id.clone(),
                                command,
                                result: serde_json::json!({
                                    "ok": false,
                                    "status": status,
                                    "error": status,
                                }),
                                outcome,
                                generation,
                                identity: command_identity,
                            })).await
                            .is_err()
                        {
                            stop = true;
                            break;
                        }
                        continue;
                    }
                    match ctx.run_command_with_result(&msg.command, &msg.payload) {
                        Ok(BackendCommandRun::Suspended { task, state }) => {
                            refresh_interval(&ctx, &mut interval_ms, &mut tick);
                            watch_suspended_call(call_id, &task_wakeup);
                            suspended_commands.insert(task, SuspendedCommand {
                                call_id,
                                command,
                                generation,
                                identity: command_identity,
                            });
                            if let Some(payload) = state {
                                if !publish_changed_update(
                                    &tx,
                                    &service_name,
                                    &module_id,
                                    &mut last_state_fingerprint,
                                    payload,
                                    &identity_handle,
                                ).await {
                                    stop = true;
                                    break;
                                }
                            }
                            if !publish_script_events(
                                &tx,
                                &service_name,
                                &module_id,
                                ctx.drain_events(),
                                &identity_handle,
                            ).await {
                                stop = true;
                            }
                        }
                        Ok(BackendCommandRun::Finished(outcome)) => {
                            refresh_interval(&ctx, &mut interval_ms, &mut tick);
                            let terminal_outcome = terminal_outcome(&outcome);
                            finish_call(call_id);
                            if tx.send(BackendServiceEvent::CommandResult(BackendCommandResult {
                                call_id,
                                service: service_name.clone(),
                                source_module: module_id.clone(),
                                command,
                                result: outcome.result,
                                outcome: terminal_outcome,
                                generation,
                                identity: command_identity,
                            })).await.is_err() {
                                stop = true;
                                break;
                            }
                            if let Some(payload) = outcome.state {
                                if !publish_changed_update(
                                    &tx,
                                    &service_name,
                                    &module_id,
                                    &mut last_state_fingerprint,
                                    payload,
                                    &identity_handle,
                                ).await {
                                    stop = true;
                                    break;
                                }
                            }
                            if !publish_script_events(
                                &tx,
                                &service_name,
                                &module_id,
                                ctx.drain_events(),
                                &identity_handle,
                            ).await {
                                stop = true;
                            }
                        }
                        Err(err) => {
                            finish_call(call_id);
                            let _ = tx.send(BackendServiceEvent::CommandResult(BackendCommandResult {
                                call_id,
                                service: service_name.clone(),
                                source_module: module_id.clone(),
                                command,
                                result: serde_json::json!({
                                    "ok": false,
                                    "status": "failed",
                                    "error": err.to_string(),
                                }),
                                outcome: BackendCommandOutcome::Failed,
                                generation,
                                identity: command_identity,
                            })).await;
                            refresh_interval(&ctx, &mut interval_ms, &mut tick);
                        }
                    }
                }
                if stop { break; }
            }
        }
    }
    for (_, pending) in suspended_commands {
        let _ = send_command_result(
            &tx,
            &service_name,
            &module_id,
            pending,
            BackendCommandOutcome::StaleGeneration,
            serde_json::json!({
                "ok": false,
                "status": "stale_generation",
                "error": "backend runtime stopped before the command finished",
            }),
        )
        .await;
    }
    while let Some(pending) = cmd_rx.try_recv() {
        let pending_generation = call_generation(pending.call_id, generation);
        let pending_identity = call_identity(pending.call_id, backend_identity(&identity_handle));
        finish_call(pending.call_id);
        let _ = tx
            .send(BackendServiceEvent::CommandResult(BackendCommandResult {
                call_id: pending.call_id,
                service: service_name.clone(),
                source_module: module_id.clone(),
                command: pending.command,
                result: serde_json::json!({
                    "ok": false,
                    "status": "stale_generation",
                    "error": "backend runtime stopped before dispatch",
                }),
                outcome: BackendCommandOutcome::StaleGeneration,
                generation: pending_generation,
                identity: pending_identity,
            }))
            .await;
    }
}

/// A command whose handler suspended on a host operation.
struct SuspendedCommand {
    call_id: CallId,
    command: String,
    generation: u64,
    identity: mesh_core_runtime::BackendIdentity,
}

fn terminal_outcome(
    outcome: &mesh_core_scripting::backend::BackendCommandOutcome,
) -> BackendCommandOutcome {
    if outcome.error.is_some()
        || outcome.result.get("ok").and_then(|value| value.as_bool()) == Some(false)
    {
        BackendCommandOutcome::Failed
    } else {
        BackendCommandOutcome::Completed
    }
}

async fn send_command_result(
    tx: &BackendEventSender,
    service_name: &Arc<str>,
    module_id: &Arc<str>,
    pending: SuspendedCommand,
    outcome: BackendCommandOutcome,
    result: serde_json::Value,
) -> bool {
    finish_call(pending.call_id);
    tx.send(BackendServiceEvent::CommandResult(BackendCommandResult {
        call_id: pending.call_id,
        service: Arc::clone(service_name),
        source_module: Arc::clone(module_id),
        command: pending.command,
        result,
        outcome,
        generation: pending.generation,
        identity: pending.identity,
    }))
    .await
    .is_ok()
}

/// Resolve when a backend task is due or a host operation or cancellation
/// woke the loop.
async fn task_ready(wakeup: &tokio::sync::Notify, deadline: Option<std::time::Instant>) {
    let due = async {
        match deadline {
            Some(deadline) => {
                tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)).await
            }
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        _ = wakeup.notified() => {}
        _ = due => {}
    }
}

async fn send_task_failure(
    tx: &BackendEventSender,
    service_name: &Arc<str>,
    module_id: &Arc<str>,
    error: BackendScriptError,
    identity_handle: &std::sync::Arc<std::sync::RwLock<mesh_core_runtime::BackendIdentity>>,
) -> bool {
    tx.send(BackendServiceEvent::CallbackFailed {
        service: Arc::clone(service_name),
        source_module: Arc::clone(module_id),
        stage: "task".into(),
        count: 1,
        message: error.to_string(),
        identity: backend_identity(identity_handle),
    })
    .await
    .is_ok()
}

async fn demand_changed(
    demand: &mut Option<tokio::sync::watch::Receiver<bool>>,
) -> Result<(), tokio::sync::watch::error::RecvError> {
    match demand {
        Some(demand) => demand.changed().await,
        None => std::future::pending().await,
    }
}

async fn next_observation(observed: &Option<ServiceInbox>) -> ServiceObservation {
    match observed {
        Some(inbox) => inbox.next().await,
        None => std::future::pending().await,
    }
}

/// Report a failed `on_demand` or `on_service_event` hook. It counts toward
/// no failure streak, so a provider that cannot adjust its sources or react to
/// another service keeps serving commands.
async fn send_hook_failure(
    tx: &BackendEventSender,
    service_name: &Arc<str>,
    module_id: &Arc<str>,
    stage: &str,
    error: BackendScriptError,
    identity_handle: &std::sync::Arc<std::sync::RwLock<mesh_core_runtime::BackendIdentity>>,
) -> bool {
    tx.send(BackendServiceEvent::CallbackFailed {
        service: Arc::clone(service_name),
        source_module: Arc::clone(module_id),
        stage: stage.into(),
        count: 1,
        message: error.to_string(),
        identity: backend_identity(identity_handle),
    })
    .await
    .is_ok()
}

/// Report a failed poll. Returns false once failures in a row reach
/// `MAX_CONSECUTIVE_CALLBACK_FAILURES` and the provider must stop.
async fn record_poll_failure(
    tx: &BackendEventSender,
    service_name: &Arc<str>,
    module_id: &Arc<str>,
    error: BackendScriptError,
    consecutive_failures: &mut u32,
    identity_handle: &std::sync::Arc<std::sync::RwLock<mesh_core_runtime::BackendIdentity>>,
) -> bool {
    *consecutive_failures += 1;
    let message = error.to_string();
    let _ = tx
        .send(BackendServiceEvent::CallbackFailed {
            service: Arc::clone(service_name),
            source_module: Arc::clone(module_id),
            stage: "poll".to_string(),
            count: *consecutive_failures,
            message: message.clone(),
            identity: backend_identity(identity_handle),
        })
        .await;
    if *consecutive_failures < MAX_CONSECUTIVE_CALLBACK_FAILURES {
        return true;
    }
    let _ = tx
        .send(BackendServiceEvent::Failed {
            service: Arc::clone(service_name),
            source_module: Arc::clone(module_id),
            stage: "poll".to_string(),
            message,
            identity: backend_identity(identity_handle),
        })
        .await;
    false
}

async fn dispatch_stream_events(
    ctx: &mut BackendScriptContext,
    events: Vec<StreamEvent>,
    tx: &BackendEventSender,
    service_name: &Arc<str>,
    module_id: &Arc<str>,
    identity_handle: &std::sync::Arc<std::sync::RwLock<mesh_core_runtime::BackendIdentity>>,
    last_state_fingerprint: &mut Option<u64>,
    active_interval_ms: &mut u64,
    tick: &mut tokio::time::Interval,
    stream_failures: &mut u32,
) -> bool {
    if events.is_empty() {
        return true;
    }
    if ctx.has_stream_event_handler() {
        for event in events {
            let result = ctx.run_stream_event(&event);
            if !publish_stream_callback_result(
                result,
                tx,
                service_name,
                module_id,
                last_state_fingerprint,
                ctx,
                active_interval_ms,
                tick,
                &identity_handle,
                stream_failures,
            )
            .await
            {
                return false;
            }
        }
        return true;
    }

    // Preserve the old Lua hook ABI, but batch only adjacent lines from the
    // same stream identity. Two identical programs can never be merged.
    let mut current: Option<(StreamHandle, Vec<String>)> = None;
    for event in events {
        match event.kind {
            StreamEventKind::Line(line) => {
                if current
                    .as_ref()
                    .is_some_and(|(stream, _)| stream.id() == event.stream.id())
                {
                    current.as_mut().unwrap().1.push(line);
                } else {
                    if let Some((stream, lines)) = current.take() {
                        if !publish_stream_callback_result(
                            ctx.run_stream_batch_for_stream(&stream, &lines),
                            tx,
                            service_name,
                            module_id,
                            last_state_fingerprint,
                            ctx,
                            active_interval_ms,
                            tick,
                            &identity_handle,
                            stream_failures,
                        )
                        .await
                        {
                            return false;
                        }
                    }
                    current = Some((event.stream, vec![line]));
                }
            }
            kind @ (StreamEventKind::Started
            | StreamEventKind::Eof
            | StreamEventKind::Failed(_)
            | StreamEventKind::Exited(_)
            | StreamEventKind::Overflow { .. }) => {
                if let Some((stream, lines)) = current.take() {
                    if !publish_stream_callback_result(
                        ctx.run_stream_batch_for_stream(&stream, &lines),
                        tx,
                        service_name,
                        module_id,
                        last_state_fingerprint,
                        ctx,
                        active_interval_ms,
                        tick,
                        &identity_handle,
                        stream_failures,
                    )
                    .await
                    {
                        return false;
                    }
                }
                if let StreamEventKind::Exited(status) = kind
                    && !publish_stream_callback_result(
                        ctx.run_stream_closed(&event.stream, status.success),
                        tx,
                        service_name,
                        module_id,
                        last_state_fingerprint,
                        ctx,
                        active_interval_ms,
                        tick,
                        &identity_handle,
                        stream_failures,
                    )
                    .await
                {
                    return false;
                }
            }
        }
    }
    if let Some((stream, lines)) = current {
        if !publish_stream_callback_result(
            ctx.run_stream_batch_for_stream(&stream, &lines),
            tx,
            service_name,
            module_id,
            last_state_fingerprint,
            ctx,
            active_interval_ms,
            tick,
            &identity_handle,
            stream_failures,
        )
        .await
        {
            return false;
        }
    }
    true
}

async fn publish_stream_callback_result(
    result: Result<Option<BackendState>, BackendScriptError>,
    tx: &BackendEventSender,
    service_name: &Arc<str>,
    module_id: &Arc<str>,
    last_state_fingerprint: &mut Option<u64>,
    ctx: &mut BackendScriptContext,
    active_interval_ms: &mut u64,
    tick: &mut tokio::time::Interval,
    identity_handle: &std::sync::Arc<std::sync::RwLock<mesh_core_runtime::BackendIdentity>>,
    stream_failures: &mut u32,
) -> bool {
    if result.is_ok() && ctx.stream_in_flight() {
        refresh_interval(ctx, active_interval_ms, tick);
        return true;
    }
    if result.is_ok() {
        *stream_failures = 0;
    }
    let keep_running = match result {
        Ok(Some(payload)) => {
            publish_changed_update(
                tx,
                service_name,
                module_id,
                last_state_fingerprint,
                payload,
                identity_handle,
            )
            .await
                && publish_script_events(
                    tx,
                    service_name,
                    module_id,
                    ctx.drain_events(),
                    identity_handle,
                )
                .await
        }
        Ok(None) => {
            publish_script_events(
                tx,
                service_name,
                module_id,
                ctx.drain_events(),
                identity_handle,
            )
            .await
        }
        Err(err) => {
            *stream_failures += 1;
            let message = err.to_string();
            let _ = tx
                .send(BackendServiceEvent::CallbackFailed {
                    service: service_name.clone(),
                    source_module: module_id.clone(),
                    stage: "stream".to_string(),
                    count: *stream_failures,
                    message: message.clone(),
                    identity: backend_identity(identity_handle),
                })
                .await;
            if *stream_failures >= MAX_CONSECUTIVE_CALLBACK_FAILURES {
                let _ = tx
                    .send(BackendServiceEvent::Failed {
                        service: service_name.clone(),
                        source_module: module_id.clone(),
                        stage: "stream".to_string(),
                        message,
                        identity: backend_identity(identity_handle),
                    })
                    .await;
                false
            } else {
                true
            }
        }
    };
    // Stream callbacks can change the schedule just like poll and command
    // callbacks. Reconcile before processing the next event so a provider
    // does not remain on the previous interval until a stale poll tick fires.
    refresh_interval(ctx, active_interval_ms, tick);
    keep_running
}

async fn publish_script_events(
    tx: &BackendEventSender,
    service_name: &Arc<str>,
    module_id: &Arc<str>,
    events: Vec<mesh_core_scripting::BackendScriptEvent>,
    _identity_handle: &std::sync::Arc<std::sync::RwLock<mesh_core_runtime::BackendIdentity>>,
) -> bool {
    for event in events {
        let event_identity = event.identity;
        if let Err(message) = mesh_core_runtime::validate_json(
            &event.payload,
            MAX_COMMAND_PAYLOAD_BYTES,
            MAX_COMMAND_JSON_DEPTH,
            "backend event payload",
        ) {
            let _ = tx
                .send(BackendServiceEvent::Failed {
                    service: Arc::clone(service_name),
                    source_module: Arc::clone(module_id),
                    stage: "event".to_string(),
                    message,
                    identity: event_identity,
                })
                .await;
            return false;
        }
        if tx
            .send(BackendServiceEvent::InterfaceEvent(BackendInterfaceEvent {
                service: Arc::clone(service_name),
                source_module: Arc::clone(module_id),
                name: event.name,
                payload: event.payload,
                generation: event.generation,
                identity: event.identity,
            }))
            .await
            .is_err()
        {
            return false;
        }
    }
    true
}

async fn publish_changed_update(
    tx: &BackendEventSender,
    service_name: &Arc<str>,
    module_id: &Arc<str>,
    last_state_fingerprint: &mut Option<u64>,
    payload: BackendState,
    identity_handle: &std::sync::Arc<std::sync::RwLock<mesh_core_runtime::BackendIdentity>>,
) -> bool {
    let fingerprint = payload.fingerprint();
    if Some(fingerprint) == *last_state_fingerprint {
        return true;
    }
    let sent = tx
        .send(BackendServiceEvent::Update(BackendServiceUpdate {
            service: Arc::clone(service_name),
            source_module: Arc::clone(module_id),
            payload: payload.into_payload(),
            identity: backend_identity(identity_handle),
        }))
        .await
        .is_ok();
    if sent {
        *last_state_fingerprint = Some(fingerprint);
    }
    sent
}

fn bounded_poll_interval_ms(ctx: &BackendScriptContext) -> u64 {
    ctx.poll_interval_ms().max(MIN_POLL_INTERVAL_MS)
}

fn make_interval(interval_ms: u64, immediate: bool) -> tokio::time::Interval {
    let duration = Duration::from_millis(interval_ms);
    let mut interval = if immediate {
        tokio::time::interval(duration)
    } else {
        tokio::time::interval_at(tokio::time::Instant::now() + duration, duration)
    };
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    interval
}

async fn wait_scheduled_refresh(ctx: &BackendScriptContext) {
    let notify = ctx.refresh_notify();
    loop {
        match ctx.scheduled_refresh_deadline() {
            Some(deadline) => {
                tokio::select! {
                    _ = tokio::time::sleep_until(deadline) => return,
                    _ = notify.notified() => {}
                }
            }
            None => notify.notified().await,
        }
    }
}

fn refresh_interval(
    ctx: &BackendScriptContext,
    active_interval_ms: &mut u64,
    tick: &mut tokio::time::Interval,
) {
    let next_interval_ms = bounded_poll_interval_ms(ctx);
    if next_interval_ms != *active_interval_ms {
        *active_interval_ms = next_interval_ms;
        *tick = make_interval(next_interval_ms, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    #[tokio::test]
    async fn validated_state_suppresses_duplicates_and_tracks_only_delivered_updates() {
        let mut context = BackendScriptContext::new_with_settings_and_capabilities(
            "@test/state-fingerprint",
            serde_json::json!({}),
            CapabilitySet::default(),
        );
        context.load_script("state = { nested = { value = 1 } } function start() end function on_poll() state.nested.value += 1 end").unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let sender = BackendEventSender::Unbounded(tx);
        let service = Arc::from("test");
        let module = Arc::from("@test/state-fingerprint");
        let identity = Arc::new(std::sync::RwLock::new(BackendIdentity::default()));
        let mut last = None;
        let initial = context.call_init().unwrap().unwrap();
        assert!(
            publish_changed_update(&sender, &service, &module, &mut last, initial, &identity).await
        );
        assert!(matches!(
            rx.try_recv().unwrap(),
            BackendServiceEvent::Update(_)
        ));
        let duplicate = context.take_service_state_snapshot().unwrap().unwrap();
        assert!(
            publish_changed_update(&sender, &service, &module, &mut last, duplicate, &identity)
                .await
        );
        assert!(rx.try_recv().is_err());
        let changed = context.run_poll().unwrap().unwrap();
        assert!(
            publish_changed_update(&sender, &service, &module, &mut last, changed, &identity).await
        );
        let BackendServiceEvent::Update(update) = rx.try_recv().unwrap() else {
            panic!("expected changed state")
        };
        assert_eq!(update.payload["nested"]["value"], 2);
        let delivered = last;
        drop(rx);
        let undelivered = context.run_poll().unwrap().unwrap();
        assert!(
            !publish_changed_update(
                &sender,
                &service,
                &module,
                &mut last,
                undelivered,
                &identity
            )
            .await
        );
        assert_eq!(last, delivered);
    }

    fn cmd(name: &str, value: i64, coalesce: bool) -> BackendServiceCommand {
        BackendServiceCommand {
            call_id: CallId::next(),
            command: name.to_string(),
            payload: serde_json::json!({ "v": value }),
            coalesce,
        }
    }

    fn coalesce_for_test(batch: Vec<BackendServiceCommand>) -> Vec<BackendServiceCommand> {
        let mut latest_index = HashMap::new();
        coalesce_command_batch(batch, &mut latest_index, None)
    }

    #[test]
    fn coalesce_drops_earlier_duplicates_keeps_latest_payload() {
        let batch = vec![
            cmd("set_volume", 10, true),
            cmd("set_volume", 20, true),
            cmd("set_volume", 30, true),
        ];
        let out = coalesce_for_test(batch);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].command, "set_volume");
        assert_eq!(out[0].payload, serde_json::json!({ "v": 30 }));
    }

    #[test]
    fn coalesce_preserves_non_coalescable_commands_in_order() {
        let batch = vec![
            cmd("volume_up", 0, false),
            cmd("volume_up", 0, false),
            cmd("volume_up", 0, false),
        ];
        let out = coalesce_for_test(batch);
        assert_eq!(out.len(), 3);
    }

    #[test]
    fn coalesce_preserves_order_around_dropped_duplicates() {
        let batch = vec![
            cmd("set_volume", 10, true),
            cmd("toggle_mute", 0, false),
            cmd("set_volume", 20, true),
            cmd("set_volume", 30, true),
        ];
        let out = coalesce_for_test(batch);
        let names: Vec<_> = out.iter().map(|c| c.command.as_str()).collect();
        assert_eq!(names, vec!["toggle_mute", "set_volume"]);
        assert_eq!(out[1].payload, serde_json::json!({ "v": 30 }));
    }

    #[test]
    fn coalesce_does_not_collapse_distinct_coalescable_commands() {
        let batch = vec![cmd("set_volume", 50, true), cmd("set_muted", 1, true)];
        let out = coalesce_for_test(batch);
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn coalesce_keeps_distinct_targets_and_drops_stale_updates_per_target() {
        let batch = vec![
            BackendServiceCommand {
                call_id: CallId::next(),
                command: "set_volume".to_string(),
                payload: serde_json::json!({ "device_id": "a", "value": 10 }),
                coalesce: true,
            },
            BackendServiceCommand {
                call_id: CallId::next(),
                command: "set_volume".to_string(),
                payload: serde_json::json!({ "device_id": "b", "value": 20 }),
                coalesce: true,
            },
            BackendServiceCommand {
                call_id: CallId::next(),
                command: "set_volume".to_string(),
                payload: serde_json::json!({ "device_id": "a", "value": 30 }),
                coalesce: true,
            },
        ];
        let registry = mesh_core_scripting::BackendCommandRegistry::from_specs(
            [mesh_core_scripting::BackendCommandSpec {
                name: "set_volume".into(),
                arguments: vec![],
                returns: None,
                coalesce: serde_json::from_value(serde_json::json!({"key":["device_id"]})).unwrap(),
            }],
            HashMap::new(),
        );
        let out = coalesce_command_batch(batch, &mut HashMap::new(), Some(&registry));
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].payload["device_id"], "b");
        assert_eq!(out[1].payload["value"], 30);
    }

    #[test]
    fn coalesce_does_not_guess_identity_from_domain_field_names() {
        let mut first = cmd("set", 1, true);
        first.payload = serde_json::json!({"device_id":"a"});
        let mut second = cmd("set", 2, true);
        second.payload = serde_json::json!({"device_id":"b"});
        let out = coalesce_for_test(vec![first, second]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].payload["device_id"], "b");
    }

    #[test]
    fn coalesce_preserves_missing_declared_keys_and_arbitrary_targets() {
        let registry = mesh_core_scripting::BackendCommandRegistry::from_specs(
            [mesh_core_scripting::BackendCommandSpec {
                name: "set".into(),
                arguments: vec![],
                returns: None,
                coalesce: serde_json::from_value(serde_json::json!({"key":["channel"]})).unwrap(),
            }],
            HashMap::new(),
        );
        let mut batch = Vec::new();
        for payload in [
            serde_json::json!({"channel":"a", "device_id":"old"}),
            serde_json::json!({"channel":"b"}),
            serde_json::json!({"value":3}),
            serde_json::json!({"channel":"a", "device_id":"new"}),
            serde_json::json!({"value":5}),
        ] {
            let mut command = cmd("set", 0, true);
            command.payload = payload;
            batch.push(command);
        }
        let out = coalesce_command_batch(batch, &mut HashMap::new(), Some(&registry));
        assert_eq!(out.len(), 4);
        assert_eq!(out[0].payload["channel"], "b");
        assert_eq!(out[1].payload["value"], 3);
        assert_eq!(out[2].payload["device_id"], "new");
        assert_eq!(out[3].payload["value"], 5);
    }

    #[test]
    fn command_json_policy_enforces_shared_bytes_and_depth() {
        let oversized = serde_json::json!({
            "value": "x".repeat(MAX_COMMAND_PAYLOAD_BYTES),
        });
        assert!(validate_command_payload(&oversized).is_err());

        let mut nested = serde_json::json!(null);
        for _ in 0..=MAX_COMMAND_JSON_DEPTH {
            nested = serde_json::json!([nested]);
        }
        assert!(validate_command_payload(&nested).is_err());
    }

    #[tokio::test]
    async fn bounded_event_sender_waits_for_space_instead_of_failing() {
        let (tx, mut rx) = mpsc::channel(1);
        let sender = BackendEventSender::Bounded(tx);
        let event = BackendServiceEvent::Started {
            service: Arc::from("test"),
            source_module: Arc::from("test"),
            identity: BackendIdentity::default(),
        };
        assert!(sender.send(event.clone()).await.is_ok());
        let blocked = sender.send(event.clone());
        tokio::pin!(blocked);
        assert!(
            tokio::time::timeout(Duration::from_millis(20), &mut blocked)
                .await
                .is_err(),
            "a full queue applies backpressure"
        );
        assert!(rx.recv().await.is_some());
        assert!(blocked.await.is_ok());
        drop(rx);
        assert!(
            sender.send(event).await.is_err(),
            "a closed queue still fails"
        );
    }

    #[tokio::test]
    async fn detached_send_delivers_through_a_full_bounded_queue() {
        let (tx, mut rx) = mpsc::channel(1);
        let sender = BackendEventSender::Bounded(tx);
        let event = BackendServiceEvent::Started {
            service: Arc::from("test"),
            source_module: Arc::from("test"),
            identity: BackendIdentity::default(),
        };
        sender.send_detached(event.clone());
        sender.send_detached(event);
        assert!(rx.recv().await.is_some());
        assert!(
            tokio::time::timeout(Duration::from_secs(1), rx.recv())
                .await
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn call_control_produces_terminal_timeout_and_cancel_outcomes() {
        let timed_out = CallId::next();
        register_call(timed_out, Duration::ZERO);
        assert_eq!(
            take_pre_execution_outcome(timed_out),
            Some(BackendCommandOutcome::TimedOut)
        );

        let cancelled = CallId::next();
        register_call(cancelled, Duration::from_secs(1));
        assert!(cancel_call(cancelled));
        assert_eq!(
            take_pre_execution_outcome(cancelled),
            Some(BackendCommandOutcome::Cancelled)
        );
    }

    #[tokio::test]
    async fn bounded_backend_rejects_a_command_from_an_old_generation() {
        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::channel(BACKEND_COMMAND_QUEUE_CAPACITY);
        let task = tokio::spawn(spawn_backend_service_bounded(
            "@test/stale-generation".to_string(),
            "audio".to_string(),
            CapabilitySet::default(),
            serde_json::json!({}),
            "function start()\nend\nfunction on_command_ping()\nreturn { ok = true }\nend"
                .to_string(),
            event_tx,
            cmd_rx,
            None,
            9,
        ));
        let call_id = CallId::next();
        register_call_for_generation(call_id, Duration::from_secs(1), 8);
        cmd_tx
            .send(BackendServiceCommand {
                call_id,
                command: "ping".to_string(),
                payload: serde_json::json!({}),
                coalesce: false,
            })
            .await
            .unwrap();
        let result = next_command_result(
            &mut event_rx,
            "stale generation must produce a terminal result",
        )
        .await;
        assert_eq!(result.outcome, BackendCommandOutcome::StaleGeneration);
        assert_eq!(result.generation, 8);
        drop(cmd_tx);
        drop(event_rx);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("bounded backend task should exit")
            .expect("bounded backend task should not panic");
    }

    #[tokio::test]
    async fn bounded_backend_tags_updates_and_lifecycle_with_backend_identity() {
        let (event_tx, mut event_rx) = mpsc::channel(BACKEND_EVENT_QUEUE_CAPACITY);
        let (cmd_tx, cmd_rx) = mpsc::channel(BACKEND_COMMAND_QUEUE_CAPACITY);
        let identity = BackendIdentity::new(12, 4);
        let identity_handle = std::sync::Arc::new(std::sync::RwLock::new(identity));
        let task = tokio::spawn(
            spawn_backend_service_bounded_with_events_and_queue_with_identity(
                "@test/identity".to_string(),
                "audio".to_string(),
                CapabilitySet::default(),
                serde_json::json!({}),
                "state = { available = true }\nfunction start()\nend".to_string(),
                event_tx,
                cmd_rx,
                None,
                None,
                17,
                identity,
                identity_handle,
            ),
        );

        let update = loop {
            let event = tokio::time::timeout(Duration::from_secs(1), event_rx.recv())
                .await
                .expect("identity update should be published")
                .expect("backend event channel should stay open");
            if let BackendServiceEvent::Update(update) = event {
                break update;
            }
        };
        assert_eq!(update.identity, identity);
        let started = tokio::time::timeout(Duration::from_secs(1), event_rx.recv())
            .await
            .expect("lifecycle event should be published")
            .expect("backend event channel should stay open");
        match started {
            BackendServiceEvent::Started {
                identity: started_identity,
                ..
            } => assert_eq!(started_identity, identity),
            other => panic!("expected started lifecycle event, got {other:?}"),
        }

        drop(cmd_tx);
        drop(event_rx);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("backend task should exit")
            .expect("backend task should not panic");
    }

    fn bundled_backend_script_path(module_slug: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
            "../../../../modules/backend/{module_slug}/src/main.luau"
        ))
    }

    fn fixture_backend_script_path(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../scripting/tests/fixtures")
            .join(name)
            .join("src/main.luau")
    }

    async fn next_update(
        rx: &mut mpsc::UnboundedReceiver<BackendServiceEvent>,
        reason: &str,
    ) -> BackendServiceUpdate {
        loop {
            let event = tokio::time::timeout(Duration::from_secs(1), rx.recv())
                .await
                .expect(reason)
                .expect("event channel should stay open");
            if let BackendServiceEvent::Update(update) = event {
                return update;
            }
        }
    }

    async fn next_command_result(
        rx: &mut mpsc::UnboundedReceiver<BackendServiceEvent>,
        reason: &str,
    ) -> BackendCommandResult {
        loop {
            let event = tokio::time::timeout(Duration::from_secs(1), rx.recv())
                .await
                .expect(reason)
                .expect("event channel should stay open");
            if let BackendServiceEvent::CommandResult(result) = event {
                return result;
            }
        }
    }

    async fn next_interface_event(
        rx: &mut mpsc::UnboundedReceiver<BackendServiceEvent>,
        reason: &str,
    ) -> BackendInterfaceEvent {
        loop {
            let event = tokio::time::timeout(Duration::from_secs(1), rx.recv())
                .await
                .expect(reason)
                .expect("event channel should stay open");
            if let BackendServiceEvent::InterfaceEvent(event) = event {
                return event;
            }
        }
    }

    #[tokio::test]
    async fn committed_settings_refresh_after_a_suspended_poll_without_restarting() {
        let config = |unit| serde_json::json!({"unit": unit});
        let (settings, updates) = tokio::sync::watch::channel(config("C"));
        let (events, mut rx) = mpsc::unbounded_channel();
        let (commands, command_rx) = mpsc::unbounded_channel();
        let source = r#"
            state = { polls = 0, unit = "" }
            local polling = false
            function start()
                mesh.service.set_poll_interval(1)
            end
            function on_command_probe() return { ok = true, polling = polling } end
            function on_poll()
                mesh.service.set_poll_interval(600000)
                assert(not polling)
                polling = true
                local unit = mesh.config().unit
                if unit == "C" then
                    while mesh.config().unit == unit do task.sleep(1) end
                end
                state.polls += 1
                state.unit = unit
                polling = false
            end
        "#;
        let identity = BackendIdentity::default();
        let task = tokio::spawn(spawn_backend_service_inner(
            "@test/weather".into(),
            "weather".into(),
            CapabilitySet::default(),
            BackendSettings::Live(updates),
            source.into(),
            None,
            BackendEventSender::Unbounded(events),
            CommandSource::Unbounded(command_rx).into(),
            None,
            None,
            0,
            identity,
            Arc::new(std::sync::RwLock::new(identity)),
            None,
            None,
            None,
            None,
        ));
        next_update(&mut rx, "initial state").await;
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let (_, probe) = command("probe", serde_json::json!({}));
                commands.send(probe).unwrap();
                if next_command_result(&mut rx, "probe should run during poll")
                    .await
                    .result["polling"]
                    == true
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .expect("periodic poll should suspend");
        settings.send_replace(config("F"));
        let first = next_update(&mut rx, "in-flight poll completes").await;
        assert_eq!(first.payload["unit"], "C");
        let refreshed = next_update(&mut rx, "settings request one fresh poll").await;
        assert_eq!(refreshed.payload["unit"], "F");
        assert_eq!(refreshed.payload["polls"], 2);
        drop(commands);
        task.await.unwrap();
    }

    #[tokio::test]
    async fn spawn_backend_service_passes_settings_into_backend_context() {
        let (update_tx, mut update_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();

        let task = tokio::spawn(spawn_backend_service(
            "@test/settings".to_string(),
            "settings".to_string(),
            CapabilitySet::default(),
            serde_json::json!({
                "label": "demo",
                "nested": { "enabled": true }
            }),
            "function start()\nmesh.service.set_poll_interval(1000)\non_poll()\nend\n\
             function on_poll()\nlocal cfg = mesh.config()\nmesh.service.emit({ label = cfg.label, enabled = cfg.nested.enabled })\nend".to_string(),
            update_tx,
            cmd_rx,
        ));

        let update = next_update(&mut update_rx, "backend should emit initial payload").await;
        assert_eq!(update.service.as_ref(), "settings");
        assert_eq!(update.source_module.as_ref(), "@test/settings");
        assert_eq!(
            update.payload.get("label").and_then(|v| v.as_str()),
            Some("demo")
        );
        assert_eq!(
            update.payload.get("enabled").and_then(|v| v.as_bool()),
            Some(true)
        );

        drop(cmd_tx);
        drop(update_rx);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("backend task should exit after command channel closes")
            .expect("backend task should not panic");
    }

    #[tokio::test]
    async fn spawn_backend_service_emits_initial_exported_state() {
        let (update_tx, mut update_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();

        let task = tokio::spawn(spawn_backend_service(
            "@test/exported-init".to_string(),
            "audio".to_string(),
            CapabilitySet::default(),
            serde_json::json!({}),
            "state = { available = false }\n\
             function start()\n\
               mesh.service.set_poll_interval(1000)\n\
               state = { available = true, percent = 65 }\n\
             end"
            .to_string(),
            update_tx,
            cmd_rx,
        ));

        let update = next_update(&mut update_rx, "init should publish exported state").await;
        assert_eq!(update.service.as_ref(), "audio");
        assert_eq!(update.source_module.as_ref(), "@test/exported-init");
        assert_eq!(
            update.payload.get("available").and_then(|v| v.as_bool()),
            Some(true)
        );
        assert_eq!(
            update.payload.get("percent").and_then(|v| v.as_u64()),
            Some(65)
        );

        drop(cmd_tx);
        drop(update_rx);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("backend task should exit after command channel closes")
            .expect("backend task should not panic");
    }

    #[tokio::test]
    async fn spawn_backend_service_publishes_initial_state_before_started() {
        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();

        let task = tokio::spawn(spawn_backend_service(
            "@test/ordered-startup".to_string(),
            "audio".to_string(),
            CapabilitySet::default(),
            serde_json::json!({}),
            concat!(
                "state = { available = false }\n",
                "function start()\n",
                "  state = { available = true, percent = 65 }\n",
                "end"
            )
            .to_string(),
            event_tx,
            cmd_rx,
        ));

        let first = tokio::time::timeout(Duration::from_secs(1), event_rx.recv())
            .await
            .expect("initial state should be published before readiness")
            .expect("backend event channel should stay open");
        match first {
            BackendServiceEvent::Update(update) => {
                assert_eq!(update.service.as_ref(), "audio");
                assert_eq!(update.source_module.as_ref(), "@test/ordered-startup");
                assert_eq!(update.payload["percent"], serde_json::json!(65));
            }
            other => panic!("expected initial state before readiness, got {other:?}"),
        }

        let second = tokio::time::timeout(Duration::from_secs(1), event_rx.recv())
            .await
            .expect("readiness should follow the initial state")
            .expect("backend event channel should stay open");
        assert!(matches!(second, BackendServiceEvent::Started { .. }));

        drop(cmd_tx);
        drop(event_rx);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("backend task should exit after command channel closes")
            .expect("backend task should not panic");
    }

    #[tokio::test]
    async fn spawn_backend_service_forwards_script_interface_events() {
        let (update_tx, mut update_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();

        let task = tokio::spawn(spawn_backend_service(
            "@test/audio".to_string(),
            "audio".to_string(),
            CapabilitySet::default(),
            serde_json::json!({}),
            "state = { available = true, percent = 40 }\n\
             function start()\nmesh.service.set_poll_interval(1000)\nend\n\
             function on_command_set_volume(self)\n\
               local payload = mesh.service.payload()\n\
               self.VolumeChanged:fire({ device_id = payload.device_id, level = payload.percent })\n\
             end"
            .to_string(),
            update_tx,
            cmd_rx,
        ));

        cmd_tx
            .send(BackendServiceCommand {
                call_id: CallId::from_raw(0),
                command: "set_volume".to_string(),
                payload: serde_json::json!({ "device_id": "default", "percent": 42 }),
                coalesce: false,
            })
            .unwrap();

        let event =
            next_interface_event(&mut update_rx, "command should publish interface event").await;
        assert_eq!(event.service.as_ref(), "audio");
        assert_eq!(event.source_module.as_ref(), "@test/audio");
        assert_eq!(event.name, "VolumeChanged");
        assert_eq!(
            event.payload,
            serde_json::json!({ "device_id": "default", "level": 42 })
        );

        drop(cmd_tx);
        drop(update_rx);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("backend task should exit after command channel closes")
            .expect("backend task should not panic");
    }

    #[tokio::test]
    async fn spawn_backend_service_emits_changed_exported_state_after_poll() {
        let (update_tx, mut update_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();

        let task = tokio::spawn(spawn_backend_service(
            "@test/exported-poll".to_string(),
            "audio".to_string(),
            CapabilitySet::default(),
            serde_json::json!({}),
            "state = { tick = 0 }\n\
             function start()\nmesh.service.set_poll_interval(50)\nend\n\
             function on_poll()\nstate = { tick = state.tick + 1 }\nend"
                .to_string(),
            update_tx,
            cmd_rx,
        ));

        let initial = next_update(&mut update_rx, "init should publish exported state").await;
        assert_eq!(
            initial.payload.get("tick").and_then(|v| v.as_u64()),
            Some(0)
        );

        let polled = next_update(&mut update_rx, "poll should publish changed state").await;
        assert_eq!(polled.payload.get("tick").and_then(|v| v.as_u64()), Some(1));

        drop(cmd_tx);
        drop(update_rx);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("backend task should exit after command channel closes")
            .expect("backend task should not panic");
    }

    #[tokio::test]
    async fn spawn_backend_service_emits_changed_exported_state_after_command() {
        let (update_tx, mut update_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();

        let task = tokio::spawn(spawn_backend_service(
            "@test/exported-command".to_string(),
            "audio".to_string(),
            CapabilitySet::default(),
            serde_json::json!({}),
            "state = { percent = 0 }\n\
             function start()\nmesh.service.set_poll_interval(1000)\nend\n\
             function on_command_set_volume()\n\
               local payload = mesh.service.payload()\n\
               state = { percent = payload.percent }\n\
             end"
            .to_string(),
            update_tx,
            cmd_rx,
        ));

        let initial = next_update(&mut update_rx, "init should publish exported state").await;
        assert_eq!(
            initial.payload.get("percent").and_then(|v| v.as_u64()),
            Some(0)
        );

        cmd_tx
            .send(BackendServiceCommand {
                call_id: CallId::from_raw(0),
                command: "set-volume".to_string(),
                payload: serde_json::json!({ "percent": 77 }),
                coalesce: false,
            })
            .unwrap();

        let updated = next_update(&mut update_rx, "command should publish changed state").await;
        assert_eq!(
            updated.payload.get("percent").and_then(|v| v.as_u64()),
            Some(77)
        );

        drop(cmd_tx);
        drop(update_rx);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("backend task should exit after command channel closes")
            .expect("backend task should not panic");
    }

    #[tokio::test]
    async fn spawn_backend_service_applies_runtime_poll_interval_changes() {
        let (update_tx, mut update_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();

        let task = tokio::spawn(spawn_backend_service(
            "@test/polling".to_string(),
            "polling".to_string(),
            CapabilitySet::default(),
            serde_json::json!({}),
            "local tick = 0\n\
             function start()\nmesh.service.set_poll_interval(1000)\non_poll()\nend\n\
             function on_poll()\n\
               tick = tick + 1\n\
               if tick == 1 then\n\
                 mesh.service.set_poll_interval(60)\n\
               end\n\
               mesh.service.emit({ tick = tick })\n\
             end"
            .to_string(),
            update_tx,
            cmd_rx,
        ));

        let first = next_update(&mut update_rx, "backend should emit the first poll").await;
        assert_eq!(first.payload.get("tick").and_then(|v| v.as_u64()), Some(1));

        let second = loop {
            let event = tokio::time::timeout(Duration::from_millis(250), update_rx.recv())
                .await
                .expect("poll interval update should take effect without restarting")
                .expect("update channel should stay open");
            if let BackendServiceEvent::Update(update) = event {
                break update;
            }
        };
        assert_eq!(second.payload.get("tick").and_then(|v| v.as_u64()), Some(2));

        drop(cmd_tx);
        drop(update_rx);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("backend task should exit after command channel closes")
            .expect("backend task should not panic");
    }

    #[tokio::test]
    async fn spawn_backend_service_applies_command_interval_change_after_handler() {
        let (update_tx, mut update_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();

        let task = tokio::spawn(spawn_backend_service(
            "@test/command-polling".to_string(),
            "polling".to_string(),
            CapabilitySet::default(),
            serde_json::json!({}),
            "local tick = 0\n\
             function start()\nmesh.service.set_poll_interval(1000)\non_poll()\nend\n\
             function on_poll()\n\
               tick = tick + 1\n\
               mesh.service.emit({ event = \"poll\", tick = tick })\n\
             end\n\
             function on_command_fast()\n\
               mesh.service.set_poll_interval(60)\n\
               mesh.service.emit({ event = \"command\" })\n\
             end"
            .to_string(),
            update_tx,
            cmd_rx,
        ));

        let first = next_update(&mut update_rx, "backend should emit the first poll").await;
        assert_eq!(
            first.payload.get("event").and_then(|v| v.as_str()),
            Some("poll")
        );
        assert_eq!(first.payload.get("tick").and_then(|v| v.as_u64()), Some(1));

        cmd_tx
            .send(BackendServiceCommand {
                call_id: CallId::from_raw(0),
                command: "fast".to_string(),
                payload: serde_json::json!({}),
                coalesce: false,
            })
            .unwrap();

        let command = next_update(&mut update_rx, "command handler should emit a payload").await;
        assert_eq!(
            command.payload.get("event").and_then(|v| v.as_str()),
            Some("command")
        );

        let second = loop {
            let event = tokio::time::timeout(Duration::from_millis(250), update_rx.recv())
                .await
                .expect("command interval update should affect the following poll")
                .expect("update channel should stay open");
            if let BackendServiceEvent::Update(update) = event {
                break update;
            }
        };
        assert_eq!(
            second.payload.get("event").and_then(|v| v.as_str()),
            Some("poll")
        );
        assert_eq!(second.payload.get("tick").and_then(|v| v.as_u64()), Some(2));

        drop(cmd_tx);
        drop(update_rx);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("backend task should exit after command channel closes")
            .expect("backend task should not panic");
    }

    #[tokio::test]
    async fn legacy_stream_hooks_observe_stream_close() {
        let (update_tx, mut update_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();

        let task = tokio::spawn(spawn_backend_service(
            "@test/stream-close".to_string(),
            "closing".to_string(),
            CapabilitySet::from_ids(["exec.argv:sh:[\"-c\",\"printf 'line\\\\n'; exit 3\"]"]),
            serde_json::json!({}),
            "function start()\n\
               mesh.exec_stream(\"sh\", { \"-c\", \"printf 'line\\\\n'; exit 3\" })\n\
             end\n\
             function on_stream_batch(self, _program, _lines) end\n\
             function on_stream_closed(self, program, success)\n\
               mesh.service.emit({ closed = program, success = success })\n\
             end"
            .to_string(),
            update_tx,
            cmd_rx,
        ));

        let closed = loop {
            let event = tokio::time::timeout(Duration::from_secs(2), update_rx.recv())
                .await
                .expect("stream close should reach on_stream_closed")
                .expect("update channel should stay open");
            if let BackendServiceEvent::Update(update) = event
                && update.payload.get("closed").is_some()
            {
                break update;
            }
        };
        assert_eq!(
            closed.payload.get("closed").and_then(|v| v.as_str()),
            Some("sh")
        );
        assert_eq!(
            closed.payload.get("success").and_then(|v| v.as_bool()),
            Some(false)
        );

        drop(cmd_tx);
        drop(update_rx);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("backend task should exit after command channel closes")
            .expect("backend task should not panic");
    }

    #[tokio::test]
    async fn one_failing_stream_callback_does_not_stop_the_provider() {
        let (update_tx, mut update_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();

        let task = tokio::spawn(spawn_backend_service(
            "@test/stream-error".to_string(),
            "erroring".to_string(),
            CapabilitySet::from_ids(["exec.argv:sh:[\"-c\",\"printf 'bad\\\\n'; sleep 0.2; printf 'good\\\\n'\"]"]),
            serde_json::json!({}),
            "function start()\n\
               mesh.exec_stream(\"sh\", { \"-c\", \"printf 'bad\\\\n'; sleep 0.2; printf 'good\\\\n'\" })\n\
             end\n\
             function on_stream_batch(self, _program, lines)\n\
               if lines[1] == \"bad\" then error(\"malformed line\") end\n\
               mesh.service.emit({ line = lines[1] })\n\
             end"
            .to_string(),
            update_tx,
            cmd_rx,
        ));

        let mut saw_callback_failure = false;
        let good = loop {
            let event = tokio::time::timeout(Duration::from_secs(2), update_rx.recv())
                .await
                .expect("the provider should keep handling stream lines")
                .expect("update channel should stay open");
            match event {
                BackendServiceEvent::CallbackFailed { stage, count, .. } => {
                    assert_eq!((stage.as_str(), count), ("stream", 1));
                    saw_callback_failure = true;
                }
                BackendServiceEvent::Failed { stage, .. } => {
                    panic!("one failed {stage} callback must not stop the provider")
                }
                BackendServiceEvent::Update(update) if update.payload.get("line").is_some() => {
                    break update;
                }
                _ => {}
            }
        };
        assert!(saw_callback_failure);
        assert_eq!(
            good.payload.get("line").and_then(|v| v.as_str()),
            Some("good")
        );

        drop(cmd_tx);
        drop(update_rx);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("backend task should exit after command channel closes")
            .expect("backend task should not panic");
    }

    #[tokio::test]
    async fn spawn_backend_service_applies_stream_interval_change_after_handler() {
        let (update_tx, mut update_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();

        let task = tokio::spawn(spawn_backend_service(
            "@test/stream-polling".to_string(),
            "polling".to_string(),
            CapabilitySet::from_ids(["exec.argv:sh:[\"-c\",\"printf 'changed\\\\n'\"]"]),
            serde_json::json!({}),
            "function start()\n\
               mesh.service.set_poll_interval(1000)\n\
               mesh.exec_stream(\"sh\", { \"-c\", \"printf 'changed\\\\n'\" })\n\
             end\n\
             function on_stream_batch(self, _program, _lines)\n\
               mesh.service.set_poll_interval(60)\n\
               mesh.service.emit({ source = \"stream\" })\n\
             end\n\
             function on_poll()\n\
               mesh.service.emit({ source = \"poll\" })\n\
             end"
            .to_string(),
            update_tx,
            cmd_rx,
        ));

        let stream_update = loop {
            let event = tokio::time::timeout(Duration::from_secs(1), update_rx.recv())
                .await
                .expect("stream callback should publish its state update")
                .expect("update channel should stay open");
            if let BackendServiceEvent::Update(update) = event
                && update.payload.get("source").and_then(|v| v.as_str()) == Some("stream")
            {
                break update;
            }
        };
        assert_eq!(
            stream_update.payload.get("source").and_then(|v| v.as_str()),
            Some("stream")
        );

        let poll_update = loop {
            let event = tokio::time::timeout(Duration::from_millis(300), update_rx.recv())
                .await
                .expect("stream callback interval change should affect the next poll")
                .expect("update channel should stay open");
            if let BackendServiceEvent::Update(update) = event {
                break update;
            }
        };
        assert_eq!(
            poll_update.payload.get("source").and_then(|v| v.as_str()),
            Some("poll")
        );

        drop(cmd_tx);
        drop(update_rx);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("backend task should exit after command channel closes")
            .expect("backend task should not panic");
    }

    #[tokio::test]
    async fn shell_theme_backend_runs_through_runtime_loop() {
        let script_path = fixture_backend_script_path("shell-theme");
        let script = std::fs::read_to_string(script_path).unwrap();
        let (update_tx, mut update_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();

        let task = tokio::spawn(spawn_backend_service(
            "@mesh/shell-theme".to_string(),
            "theme".to_string(),
            CapabilitySet::from_ids(["service.theme.read"]),
            serde_json::json!({}),
            script,
            update_tx,
            cmd_rx,
        ));

        let initial = next_update(
            &mut update_rx,
            "shell-theme backend should emit its initial state",
        )
        .await;
        assert_eq!(
            initial.payload.get("current").and_then(|v| v.as_str()),
            Some("tokyo-night")
        );

        cmd_tx
            .send(BackendServiceCommand {
                call_id: CallId::from_raw(0),
                command: "set-current".to_string(),
                payload: serde_json::json!({ "theme_id": "mesh-default-light" }),
                coalesce: false,
            })
            .unwrap();

        let updated = next_update(
            &mut update_rx,
            "shell-theme command should emit an updated payload",
        )
        .await;
        assert_eq!(
            updated.payload.get("current").and_then(|v| v.as_str()),
            Some("mesh-default-light")
        );
        assert_eq!(
            updated.payload.get("is_dark").and_then(|v| v.as_bool()),
            Some(false)
        );

        drop(cmd_tx);
        drop(update_rx);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("backend task should exit after command channel closes")
            .expect("backend task should not panic");
    }

    #[tokio::test]
    async fn backend_command_dispatches_set_volume_percent_payload() {
        let (update_tx, mut update_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();

        let task = tokio::spawn(spawn_backend_service(
            "@test/audio".to_string(),
            "audio".to_string(),
            CapabilitySet::default(),
            serde_json::json!({}),
            "function start()\nmesh.service.set_poll_interval(1000)\nend\n\
             function on_command_set_volume()\n\
               local payload = mesh.service.payload()\n\
               mesh.service.emit({ device_id = payload.device_id, percent = payload.percent })\n\
             end"
            .to_string(),
            update_tx,
            cmd_rx,
        ));

        cmd_tx
            .send(BackendServiceCommand {
                call_id: CallId::from_raw(0),
                command: "set_volume".to_string(),
                payload: serde_json::json!({
                    "device_id": "default",
                    "percent": 42
                }),
                coalesce: false,
            })
            .unwrap();

        let update = next_update(
            &mut update_rx,
            "set_volume command should emit percent payload",
        )
        .await;
        assert_eq!(update.service.as_ref(), "audio");
        assert_eq!(update.source_module.as_ref(), "@test/audio");
        assert_eq!(
            update.payload.get("device_id").and_then(|v| v.as_str()),
            Some("default")
        );
        assert_eq!(
            update.payload.get("percent").and_then(|v| v.as_i64()),
            Some(42)
        );

        drop(cmd_tx);
        drop(update_rx);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("backend task should exit after command channel closes")
            .expect("backend task should not panic");
    }

    async fn assert_backend_command_handler_error_becomes_failed_result() {
        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();

        let task = tokio::spawn(spawn_backend_service(
            "@test/command-error".to_string(),
            "audio".to_string(),
            CapabilitySet::default(),
            serde_json::json!({}),
            "function start()\nmesh.service.set_poll_interval(1000)\nend\n\
             function on_command_fail()\nerror(\"command boom\")\nend"
                .to_string(),
            event_tx,
            cmd_rx,
        ));

        cmd_tx
            .send(BackendServiceCommand {
                call_id: CallId::from_raw(0),
                command: "fail".to_string(),
                payload: serde_json::json!({}),
                coalesce: false,
            })
            .unwrap();

        let result = next_command_result(
            &mut event_rx,
            "command failure should emit a caller-visible result",
        )
        .await;
        assert_eq!(result.service.as_ref(), "audio");
        assert_eq!(result.source_module.as_ref(), "@test/command-error");
        assert_eq!(result.command, "fail");
        assert_eq!(
            result.result.get("ok").and_then(|v| v.as_bool()),
            Some(false)
        );
        assert!(
            result
                .result
                .get("error")
                .and_then(|v| v.as_str())
                .is_some_and(|message| message.contains("command boom"))
        );

        let no_lifecycle_failure = tokio::time::timeout(Duration::from_millis(150), async {
            loop {
                match event_rx.recv().await {
                    Some(BackendServiceEvent::Failed { .. }) => return false,
                    Some(_) => continue,
                    None => return true,
                }
            }
        })
        .await;
        assert!(
            no_lifecycle_failure.is_err() || no_lifecycle_failure.unwrap(),
            "ordinary command failures settle through CommandResult only"
        );

        drop(cmd_tx);
        drop(event_rx);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("backend task should exit after command channel closes")
            .expect("backend task should not panic");
    }

    #[tokio::test]
    async fn backend_command_handler_error_becomes_failed_result() {
        assert_backend_command_handler_error_becomes_failed_result().await;
    }

    async fn assert_bundled_command_handler_returns_result_table() {
        let script_path = bundled_backend_script_path("pipewire-audio");
        let script = std::fs::read_to_string(script_path).unwrap();
        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();

        let task = tokio::spawn(spawn_backend_service(
            "@mesh/pipewire-audio".to_string(),
            "audio".to_string(),
            CapabilitySet::default(),
            serde_json::json!({}),
            script,
            event_tx,
            cmd_rx,
        ));

        cmd_tx
            .send(BackendServiceCommand {
                call_id: CallId::from_raw(0),
                command: "play-sound".to_string(),
                payload: serde_json::json!({ "path": "../blocked.wav" }),
                coalesce: false,
            })
            .unwrap();

        let result = next_command_result(
            &mut event_rx,
            "bundled provider command should return a result table",
        )
        .await;
        assert_eq!(result.service.as_ref(), "audio");
        assert_eq!(result.source_module.as_ref(), "@mesh/pipewire-audio");
        assert_eq!(result.command, "play-sound");
        assert_eq!(
            result.result.get("ok").and_then(|v| v.as_bool()),
            Some(false)
        );
        assert_eq!(
            result.result.get("error").and_then(|v| v.as_str()),
            Some("invalid sound path")
        );

        drop(cmd_tx);
        drop(event_rx);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("backend task should exit after command channel closes")
            .expect("backend task should not panic");
    }

    #[tokio::test]
    async fn bundled_command_handler_returns_result_table() {
        assert_bundled_command_handler_returns_result_table().await;
    }

    #[tokio::test]
    async fn spawn_backend_service_emits_init_failed_and_does_not_poll_or_dispatch_commands() {
        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();

        let task = tokio::spawn(spawn_backend_service(
            "@test/init-fails".to_string(),
            "audio".to_string(),
            CapabilitySet::default(),
            serde_json::json!({}),
            "function start()\nerror(\"init boom\")\nend\n\
             function on_poll()\nmesh.service.emit({ polled = true })\nend\n\
             function on_command_ping()\nmesh.service.emit({ command = true })\nend"
                .to_string(),
            event_tx,
            cmd_rx,
        ));

        cmd_tx
            .send(BackendServiceCommand {
                call_id: CallId::from_raw(0),
                command: "ping".to_string(),
                payload: serde_json::json!({}),
                coalesce: false,
            })
            .unwrap();

        let event = tokio::time::timeout(Duration::from_secs(1), event_rx.recv())
            .await
            .expect("init failure should emit lifecycle event")
            .expect("event channel should stay open");
        assert!(matches!(event, BackendServiceEvent::InitFailed { .. }));

        let mut terminal_records = 0;
        while terminal_records == 0 {
            let event = tokio::time::timeout(Duration::from_secs(1), event_rx.recv())
                .await
                .expect("init failure should reach terminal cleanup")
                .expect("event channel should stay open until terminal record");
            match event {
                BackendServiceEvent::Stopped { .. } => terminal_records += 1,
                BackendServiceEvent::Update(_) => {
                    panic!("init failure must not poll or dispatch commands")
                }
                _ => {}
            }
        }
        assert_eq!(
            terminal_records, 1,
            "init failure must emit one terminal record"
        );

        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("backend task should exit after init failure")
            .expect("backend task should not panic");
    }

    #[tokio::test]
    async fn spawn_backend_service_routes_load_failure_through_terminal_cleanup() {
        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let (_cmd_tx, cmd_rx) = mpsc::unbounded_channel();

        let task = tokio::spawn(spawn_backend_service(
            "@test/load-fails".to_string(),
            "audio".to_string(),
            CapabilitySet::default(),
            serde_json::json!({}),
            "this is not valid Luau".to_string(),
            event_tx,
            cmd_rx,
        ));

        let mut saw_load_failure = false;
        let mut terminal_records = 0;
        while terminal_records == 0 {
            let event = tokio::time::timeout(Duration::from_secs(1), event_rx.recv())
                .await
                .expect("load failure should reach terminal cleanup")
                .expect("event channel should stay open until terminal record");
            match event {
                BackendServiceEvent::Failed { stage, .. } => {
                    assert_eq!(stage, "load");
                    saw_load_failure = true;
                }
                BackendServiceEvent::Stopped { .. } => terminal_records += 1,
                other => panic!("unexpected load-failure event: {other:?}"),
            }
        }
        assert!(saw_load_failure);
        assert_eq!(terminal_records, 1);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("backend task should exit after load failure")
            .expect("backend task should not panic");
    }

    #[tokio::test]
    async fn spawn_backend_service_flushes_and_records_stop_hook_failure_once() {
        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();

        let task = tokio::spawn(spawn_backend_service(
            "@test/stop-fails".to_string(),
            "audio".to_string(),
            CapabilitySet::default(),
            serde_json::json!({}),
            "function start()\nmesh.service.set_poll_interval(1000)\nend\n\
             function stop()\nerror(\"stop boom\")\nend"
                .to_string(),
            event_tx,
            cmd_rx,
        ));

        let started = tokio::time::timeout(Duration::from_secs(1), event_rx.recv())
            .await
            .expect("runtime should emit Started")
            .expect("event channel should stay open");
        assert!(matches!(started, BackendServiceEvent::Started { .. }));
        drop(cmd_tx);

        let mut stop_failures = 0;
        let mut terminal_records = 0;
        while terminal_records == 0 {
            let event = tokio::time::timeout(Duration::from_secs(1), event_rx.recv())
                .await
                .expect("stop failure should reach terminal cleanup")
                .expect("event channel should stay open until terminal record");
            match event {
                BackendServiceEvent::Failed { stage, message, .. } => {
                    assert_eq!(stage, "stop");
                    assert!(message.contains("stop boom"));
                    stop_failures += 1;
                }
                BackendServiceEvent::Stopped { .. } => terminal_records += 1,
                other => panic!("unexpected stop-failure event: {other:?}"),
            }
        }
        assert_eq!(stop_failures, 1);
        assert_eq!(terminal_records, 1);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("backend task should exit after command channel closure")
            .expect("backend task should not panic");
    }

    #[tokio::test]
    async fn backend_task_deadlines_publish_without_a_poll_handler() {
        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(spawn_backend_service(
            "@test/task-deadline".into(),
            "audio".into(),
            CapabilitySet::default(),
            serde_json::json!({}),
            r#"
state = { value = 0 }
function start(self)
    task.spawn(function()
        task.sleep(10)
        state.value = 7
    end)
end
"#
            .into(),
            event_tx,
            cmd_rx,
        ));
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                match event_rx.recv().await.expect("backend event channel") {
                    BackendServiceEvent::Update(update) if update.payload["value"] == 7 => break,
                    BackendServiceEvent::Failed { message, .. } => {
                        panic!("backend failed: {message}")
                    }
                    _ => {}
                }
            }
        })
        .await
        .expect("task deadline should wake a backend with no polling");
        drop(cmd_tx);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn cancelling_backend_service_still_emits_one_terminal_record() {
        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let (_cmd_tx, cmd_rx) = mpsc::unbounded_channel();

        let task = tokio::spawn(spawn_backend_service(
            "@test/cancelled".to_string(),
            "audio".to_string(),
            CapabilitySet::default(),
            serde_json::json!({}),
            "function start()\nmesh.service.set_poll_interval(1000)\nend".to_string(),
            event_tx,
            cmd_rx,
        ));

        let started = tokio::time::timeout(Duration::from_secs(1), event_rx.recv())
            .await
            .expect("runtime should emit Started")
            .expect("event channel should stay open");
        assert!(matches!(started, BackendServiceEvent::Started { .. }));

        task.abort();
        let join = tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("cancelled backend should finish dropping")
            .expect_err("backend task should report cancellation");
        assert!(join.is_cancelled());

        let stopped = tokio::time::timeout(Duration::from_secs(1), event_rx.recv())
            .await
            .expect("cancellation should emit terminal cleanup")
            .expect("terminal event should be delivered");
        assert!(matches!(stopped, BackendServiceEvent::Stopped { .. }));
        assert!(matches!(
            event_rx.try_recv(),
            Err(mpsc::error::TryRecvError::Disconnected)
        ));
    }

    #[tokio::test]
    async fn backend_unsupported_command_returns_error_result() {
        // Sending a command name that no handler exists for must produce a CommandResult with
        // ok=false and an "error" field. It must not crash the backend or emit a Failed event.
        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();

        let task = tokio::spawn(spawn_backend_service(
            "@test/no-handler".to_string(),
            "audio".to_string(),
            CapabilitySet::default(),
            serde_json::json!({}),
            "function start()\nmesh.service.set_poll_interval(1000)\nend".to_string(),
            event_tx,
            cmd_rx,
        ));

        cmd_tx
            .send(BackendServiceCommand {
                call_id: CallId::from_raw(0),
                command: "nonexistent-command".to_string(),
                payload: serde_json::json!({}),
                coalesce: false,
            })
            .unwrap();

        let result = next_command_result(
            &mut event_rx,
            "unsupported command should emit a generic error CommandResult",
        )
        .await;
        assert_eq!(result.service.as_ref(), "audio");
        assert_eq!(result.source_module.as_ref(), "@test/no-handler");
        assert_eq!(result.command, "nonexistent-command");
        assert_eq!(
            result.result.get("ok").and_then(|v| v.as_bool()),
            Some(false),
            "unsupported command result must have ok=false"
        );
        assert!(
            result
                .result
                .get("error")
                .and_then(|v| v.as_str())
                .is_some(),
            "unsupported command result must carry an error field"
        );

        // Verify no Failed lifecycle event was emitted (unsupported commands are not failures)
        let no_failure = tokio::time::timeout(Duration::from_millis(150), async {
            loop {
                match event_rx.recv().await {
                    Some(BackendServiceEvent::Failed { .. }) => return true,
                    Some(_) => continue,
                    None => return false,
                }
            }
        })
        .await;
        assert!(
            no_failure.is_err() || !no_failure.unwrap(),
            "unsupported command must not emit a Failed lifecycle event"
        );

        drop(cmd_tx);
        drop(event_rx);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("backend task should exit after command channel closes")
            .expect("backend task should not panic");
    }

    #[tokio::test]
    async fn spawn_backend_service_reports_snapshot_failure_stage() {
        // A command handler that sets state to a non-serializable Lua value (a function) causes
        // take_service_state_snapshot() to return SnapshotFailed. The backend lifecycle must emit
        // a Failed event with stage="snapshot" so the shell can bucket it separately.
        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();

        let task = tokio::spawn(spawn_backend_service(
            "@test/snapshot-fail".to_string(),
            "audio".to_string(),
            CapabilitySet::default(),
            serde_json::json!({}),
            // The handler sets state to a function, which cannot be serialized to JSON.
            // run_command_with_result -> take_service_state_snapshot -> SnapshotFailed.
            "function start()\nmesh.service.set_poll_interval(1000)\nend\n\
             function on_command_bad_state()\n\
               state = function() end\n\
             end"
            .to_string(),
            event_tx,
            cmd_rx,
        ));

        cmd_tx
            .send(BackendServiceCommand {
                call_id: CallId::from_raw(0),
                command: "bad-state".to_string(),
                payload: serde_json::json!({}),
                coalesce: false,
            })
            .unwrap();

        let result = next_command_result(
            &mut event_rx,
            "snapshot failure should emit a terminal command result",
        )
        .await;
        assert_eq!(result.outcome, BackendCommandOutcome::Failed);
        assert_eq!(
            result.result.get("ok").and_then(|value| value.as_bool()),
            Some(false)
        );

        drop(cmd_tx);
        drop(event_rx);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("backend task should exit after command channel closes")
            .expect("backend task should not panic");
    }

    #[tokio::test]
    async fn spawn_backend_service_command_error_emits_result_without_failed_event() {
        // A command handler that raises a Lua error must:
        // 1. Emit a CommandResult with ok=false (caller-visible error result)
        // 2. Emit a Failed event with stage="command" (lifecycle visibility)
        // Both events must be present — the Failed event must not be silently dropped.
        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();

        let task = tokio::spawn(spawn_backend_service(
            "@test/cmd-err".to_string(),
            "audio".to_string(),
            CapabilitySet::default(),
            serde_json::json!({}),
            "function start()\nmesh.service.set_poll_interval(1000)\nend\n\
             function on_command_fail()\nerror(\"handler boom\")\nend"
                .to_string(),
            event_tx,
            cmd_rx,
        ));

        cmd_tx
            .send(BackendServiceCommand {
                call_id: CallId::from_raw(0),
                command: "fail".to_string(),
                payload: serde_json::json!({}),
                coalesce: false,
            })
            .unwrap();

        let result = next_command_result(
            &mut event_rx,
            "command failure should emit a caller-visible CommandResult",
        )
        .await;
        assert_eq!(
            result.result.get("ok").and_then(|v| v.as_bool()),
            Some(false),
            "CommandResult should have ok=false for handler errors"
        );
        assert!(
            result
                .result
                .get("error")
                .and_then(|v| v.as_str())
                .is_some_and(|m| m.contains("handler boom")),
            "CommandResult.error should carry the handler message"
        );

        let no_lifecycle_failure = tokio::time::timeout(Duration::from_millis(150), async {
            loop {
                match event_rx.recv().await {
                    Some(BackendServiceEvent::Failed { .. }) => return false,
                    Some(_) => continue,
                    None => return true,
                }
            }
        })
        .await;
        assert!(
            no_lifecycle_failure.is_err() || no_lifecycle_failure.unwrap(),
            "ordinary command failures settle through CommandResult only"
        );

        drop(cmd_tx);
        drop(event_rx);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("backend task should exit after command channel closes")
            .expect("backend task should not panic");
    }

    #[tokio::test]
    async fn spawn_backend_service_stops_after_three_consecutive_poll_failures() {
        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let (_cmd_tx, cmd_rx) = mpsc::unbounded_channel();

        let task = tokio::spawn(spawn_backend_service(
            "@test/poll-fails".to_string(),
            "audio".to_string(),
            CapabilitySet::default(),
            serde_json::json!({}),
            "function start()\nmesh.service.set_poll_interval(50)\nend\n\
             function on_poll()\nerror(\"poll boom\")\nend"
                .to_string(),
            event_tx,
            cmd_rx,
        ));

        let started = tokio::time::timeout(Duration::from_secs(1), event_rx.recv())
            .await
            .expect("runtime should emit Started")
            .expect("event channel should stay open");
        assert!(matches!(started, BackendServiceEvent::Started { .. }));

        for expected_count in 1..=MAX_CONSECUTIVE_CALLBACK_FAILURES {
            let event = tokio::time::timeout(Duration::from_secs(1), event_rx.recv())
                .await
                .expect("poll failure should emit lifecycle event")
                .expect("event channel should stay open");
            match event {
                BackendServiceEvent::CallbackFailed { count, message, .. } => {
                    assert_eq!(count, expected_count);
                    assert!(message.contains("poll boom"));
                }
                other => panic!("expected CallbackFailed event, got {other:?}"),
            }
        }

        let failed = tokio::time::timeout(Duration::from_secs(1), event_rx.recv())
            .await
            .expect("runtime should emit terminal failure")
            .expect("event channel should stay open");
        match failed {
            BackendServiceEvent::Failed { stage, .. } => assert_eq!(stage, "poll"),
            other => panic!("expected Failed event, got {other:?}"),
        }

        let stopped = tokio::time::timeout(Duration::from_secs(1), event_rx.recv())
            .await
            .expect("runtime should emit stopped")
            .expect("event channel should stay open");
        assert!(matches!(stopped, BackendServiceEvent::Stopped { .. }));

        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("backend task should exit after poll failure threshold")
            .expect("backend task should not panic");
    }

    #[tokio::test]
    async fn reference_media_backend_emits_initial_state() {
        let script_path = fixture_backend_script_path("reference-media");
        let script = std::fs::read_to_string(script_path).unwrap();
        let (update_tx, mut update_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();

        let task = tokio::spawn(spawn_backend_service(
            "@mesh/reference-media".to_string(),
            "media".to_string(),
            CapabilitySet::from_ids(["service.media.read", "service.media.control"]),
            serde_json::json!({
                "seed_title": "Initial Track",
                "seed_artist": "Initial Artist",
                "seed_album": "Initial Album"
            }),
            script,
            update_tx,
            cmd_rx,
        ));

        let update = next_update(
            &mut update_rx,
            "reference-media backend should emit initial state on startup",
        )
        .await;

        assert_eq!(update.service.as_ref(), "media");
        assert_eq!(update.source_module.as_ref(), "@mesh/reference-media");
        assert_eq!(
            update.payload.get("available").and_then(|v| v.as_bool()),
            Some(true),
            "initial state must have available=true"
        );
        assert_eq!(
            update.payload.get("title").and_then(|v| v.as_str()),
            Some("Initial Track"),
            "initial state must reflect config seed_title"
        );
        assert!(
            update
                .payload
                .get("state")
                .and_then(|v| v.as_str())
                .is_some(),
            "initial state must include a playback state field"
        );

        drop(cmd_tx);
        drop(update_rx);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("backend task should exit after command channel closes")
            .expect("backend task should not panic");
    }

    #[tokio::test]
    async fn reference_media_backend_command_returns_result_and_updated_state() {
        let script_path = fixture_backend_script_path("reference-media");
        let script = std::fs::read_to_string(script_path).unwrap();
        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();

        let task = tokio::spawn(spawn_backend_service(
            "@mesh/reference-media".to_string(),
            "media".to_string(),
            CapabilitySet::from_ids(["service.media.read", "service.media.control"]),
            serde_json::json!({}),
            script,
            event_tx,
            cmd_rx,
        ));

        // Wait for initial state
        let _initial = next_update(
            &mut event_rx,
            "reference-media backend should emit initial state",
        )
        .await;

        // Issue a play command — must return ok=true and update state to "playing"
        cmd_tx
            .send(BackendServiceCommand {
                call_id: CallId::from_raw(0),
                command: "play".to_string(),
                payload: serde_json::json!({ "player_id": "default" }),
                coalesce: false,
            })
            .unwrap();

        // Collect CommandResult
        let result =
            next_command_result(&mut event_rx, "play command should emit a CommandResult").await;
        assert_eq!(result.service.as_ref(), "media");
        assert_eq!(result.source_module.as_ref(), "@mesh/reference-media");
        assert_eq!(result.command, "play");
        assert_eq!(
            result.result.get("ok").and_then(|v| v.as_bool()),
            Some(true),
            "play command result must have ok=true"
        );

        // Collect updated state Update
        let updated = next_update(
            &mut event_rx,
            "play command should trigger a state update with playback_state=playing",
        )
        .await;
        assert_eq!(
            updated.payload.get("state").and_then(|v| v.as_str()),
            Some("playing"),
            "playback state must change to 'playing' after play command"
        );

        // Issue next command — must advance the track
        cmd_tx
            .send(BackendServiceCommand {
                call_id: CallId::from_raw(0),
                command: "next".to_string(),
                payload: serde_json::json!({ "player_id": "default" }),
                coalesce: false,
            })
            .unwrap();

        let next_result =
            next_command_result(&mut event_rx, "next command should emit a CommandResult").await;
        assert_eq!(
            next_result.result.get("ok").and_then(|v| v.as_bool()),
            Some(true),
            "next command result must have ok=true"
        );

        drop(cmd_tx);
        drop(event_rx);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("backend task should exit after command channel closes")
            .expect("backend task should not panic");
    }

    #[tokio::test]
    async fn reference_media_invalid_command_returns_module_scoped_failure() {
        let script_path = fixture_backend_script_path("reference-media");
        let script = std::fs::read_to_string(script_path).unwrap();
        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();

        let task = tokio::spawn(spawn_backend_service(
            "@mesh/reference-media".to_string(),
            "media".to_string(),
            CapabilitySet::from_ids(["service.media.read", "service.media.control"]),
            serde_json::json!({}),
            script,
            event_tx,
            cmd_rx,
        ));

        // Wait for initial state
        let _initial = next_update(
            &mut event_rx,
            "reference-media backend should emit initial state",
        )
        .await;

        // Issue pause when not playing — pause handler returns ok=false
        // (reference-media returns {ok=false, error="not currently playing"} from on_command_pause when state != "playing")
        cmd_tx
            .send(BackendServiceCommand {
                call_id: CallId::from_raw(0),
                command: "pause".to_string(),
                payload: serde_json::json!({ "player_id": "default" }),
                coalesce: false,
            })
            .unwrap();

        let result = next_command_result(
            &mut event_rx,
            "pause-when-not-playing should return a CommandResult",
        )
        .await;

        // Provider id must be attributable in the result
        assert_eq!(
            result.source_module.as_ref(),
            "@mesh/reference-media",
            "CommandResult source_module must identify the provider"
        );
        assert_eq!(result.service.as_ref(), "media");
        // The pause command when not playing returns ok=false
        assert_eq!(
            result.result.get("ok").and_then(|v| v.as_bool()),
            Some(false),
            "pause-when-not-playing must return ok=false"
        );
        assert!(
            result
                .result
                .get("error")
                .and_then(|v| v.as_str())
                .is_some(),
            "failed result must carry an error field attributable to @mesh/reference-media"
        );

        drop(cmd_tx);
        drop(event_rx);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("backend task should exit after command channel closes")
            .expect("backend task should not panic");
    }

    const WAITING_PROVIDER: &str = r#"
state = { ready = false }
local function wait_for(path)
    return mesh.exec("sh", {"-c", 'while [ ! -e "$1" ]; do sleep 0.01; done; printf ok', "mesh-test", path})
end
function start(self)
    state.ready = wait_for(mesh.config().start).stdout == "ok"
end
function on_command_fetch(self)
    local amount = mesh.service.payload().amount
    return { ok = wait_for(mesh.config().command).success, amount = amount }
end
function on_command_quick(self)
    return { ok = true }
end
"#;

    fn waiting_provider(
        name: &str,
    ) -> (
        PathBuf,
        mpsc::UnboundedReceiver<BackendServiceEvent>,
        mpsc::UnboundedSender<BackendServiceCommand>,
        tokio::task::JoinHandle<()>,
    ) {
        let root = std::env::temp_dir().join(format!(
            "mesh-backend-{name}-{}-{}",
            std::process::id(),
            CallId::next().raw()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(spawn_backend_service(
            format!("@test/{name}"),
            "audio".into(),
            CapabilitySet::from_ids(["exec.command"]),
            serde_json::json!({
                "start": root.join("start"),
                "command": root.join("command"),
            }),
            WAITING_PROVIDER.into(),
            event_tx,
            cmd_rx,
        ));
        (root, event_rx, cmd_tx, task)
    }

    fn command(name: &str, payload: serde_json::Value) -> (CallId, BackendServiceCommand) {
        let call_id = CallId::next();
        register_call(call_id, Duration::from_secs(5));
        (
            call_id,
            BackendServiceCommand {
                call_id,
                command: name.into(),
                payload,
                coalesce: false,
            },
        )
    }

    #[tokio::test]
    async fn provider_is_ready_only_after_a_suspended_start_finishes() {
        let (root, mut event_rx, cmd_tx, task) = waiting_provider("async-start");
        let early = tokio::time::timeout(Duration::from_millis(100), async {
            loop {
                if let BackendServiceEvent::Started { .. } = event_rx.recv().await.unwrap() {
                    break;
                }
            }
        })
        .await;
        assert!(
            early.is_err(),
            "provider became ready before start finished"
        );
        std::fs::write(root.join("start"), "").unwrap();
        let state = next_update(&mut event_rx, "start should publish its final state").await;
        assert_eq!(state.payload["ready"], true);
        drop(cmd_tx);
        tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap();
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn a_provider_retired_during_a_suspended_start_stops_at_once() {
        let (root, mut event_rx, cmd_tx, task) = waiting_provider("async-start-retired");
        let (_, queued) = command("quick", serde_json::json!({}));
        cmd_tx.send(queued).unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        drop(cmd_tx);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("a retired provider does not wait for its start")
            .unwrap();
        while let Some(event) = event_rx.recv().await {
            assert!(!matches!(event, BackendServiceEvent::Started { .. }));
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn suspended_command_replies_after_later_commands() {
        let (root, mut event_rx, cmd_tx, task) = waiting_provider("async-command");
        std::fs::write(root.join("start"), "").unwrap();
        let (slow, fetch) = command("fetch", serde_json::json!({ "amount": 4 }));
        let (quick, quick_command) = command("quick", serde_json::json!({}));
        cmd_tx.send(fetch).unwrap();
        cmd_tx.send(quick_command).unwrap();
        let first = next_command_result(&mut event_rx, "quick command should not wait").await;
        assert_eq!(first.call_id, quick);
        std::fs::write(root.join("command"), "").unwrap();
        let second = next_command_result(&mut event_rx, "suspended command should reply").await;
        assert_eq!(second.call_id, slow);
        assert_eq!(second.outcome, BackendCommandOutcome::Completed);
        assert_eq!(
            second.result,
            serde_json::json!({ "ok": true, "amount": 4 })
        );
        drop(cmd_tx);
        tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap();
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn cancelling_a_suspended_command_settles_it_as_cancelled() {
        let (root, mut event_rx, cmd_tx, task) = waiting_provider("async-cancel");
        std::fs::write(root.join("start"), "").unwrap();
        let (slow, fetch) = command("fetch", serde_json::json!({ "amount": 1 }));
        let (quick, quick_command) = command("quick", serde_json::json!({}));
        cmd_tx.send(fetch).unwrap();
        cmd_tx.send(quick_command).unwrap();
        assert_eq!(
            next_command_result(&mut event_rx, "quick command should reply")
                .await
                .call_id,
            quick
        );
        assert!(cancel_call(slow));
        let cancelled = next_command_result(&mut event_rx, "cancel should settle the call").await;
        assert_eq!(cancelled.call_id, slow);
        assert_eq!(cancelled.outcome, BackendCommandOutcome::Cancelled);
        drop(cmd_tx);
        tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap();
        let _ = std::fs::remove_dir_all(root);
    }
    #[tokio::test]
    async fn suspended_stream_callbacks_preserve_order_while_commands_run() {
        for typed in [false, true] {
            let (tx, mut rx) = mpsc::unbounded_channel();
            let (commands, command_rx) = mpsc::unbounded_channel();
            let mut source = r#"
state = { lines = "", command = false, closed = false }
function start(self)
    mesh.service.set_poll_interval(0)
    mesh.exec_stream("sh", {"-c", "printf 'a\nb\n'"})
end
function on_stream_line(self, program, line)
    task.sleep(20)
    state.lines ..= line
end
function on_stream_closed(self, program, success)
    task.sleep(0)
    state.closed = true
end
function on_command_ping(self)
    state.command = true
    return { ok = true }
end
function on_poll(self) error("disabled poll ran") end
"#
            .to_string();
            if typed {
                source.push_str(
                    r#"
function on_stream_event(self, event)
    if event.type == "line" then
        on_stream_line(self, event.stream.program, event.line)
    elseif event.type == "exited" then
        on_stream_closed(self, event.stream.program, event.success)
    end
end
"#,
                );
            }
            let task = tokio::spawn(spawn_backend_service(
                "@test/stream-coroutines".into(),
                "test".into(),
                CapabilitySet::from_ids(["exec.command"]),
                serde_json::json!({}),
                source,
                tx,
                command_rx,
            ));
            next_update(&mut rx, "initial stream provider state").await;
            commands
                .send(BackendServiceCommand {
                    call_id: CallId::from_raw(0),
                    command: "ping".into(),
                    payload: serde_json::json!({}),
                    coalesce: false,
                })
                .unwrap();
            loop {
                let update = next_update(&mut rx, "suspended stream callback should settle").await;
                if update.payload["closed"] == true {
                    assert_eq!(update.payload["lines"], "ab");
                    assert_eq!(update.payload["command"], true);
                    break;
                }
            }
            drop(commands);
            drop(rx);
            tokio::time::timeout(Duration::from_secs(3), task)
                .await
                .unwrap()
                .unwrap();
        }
    }
    #[tokio::test]
    async fn three_suspended_stream_failures_stop_the_provider() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (_commands, command_rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(spawn_backend_service(
            "@test/stream-failures".into(),
            "test".into(),
            CapabilitySet::from_ids(["exec.command"]),
            serde_json::json!({}),
            r#"
function start(self)
    mesh.service.set_poll_interval(0)
    mesh.exec_stream("sh", {"-c", "printf 'a\nb\nc\n'"})
end
function on_stream_event(self, event)
    if event.type == "line" then
        task.sleep(0)
        error("suspended stream failure")
    end
end
"#
            .into(),
            tx,
            command_rx,
        ));
        let mut failures = 0;
        loop {
            let event = tokio::time::timeout(Duration::from_secs(3), rx.recv())
                .await
                .unwrap()
                .unwrap();
            match event {
                BackendServiceEvent::CallbackFailed { stage, count, .. } if stage == "stream" => {
                    failures += 1;
                    assert_eq!(count, failures);
                }
                BackendServiceEvent::Stopped { .. } => break,
                _ => {}
            }
        }
        assert_eq!(failures, 3);
        task.await.unwrap();
    }
}

#[cfg(test)]
mod demand_tests {
    use super::*;

    const SOURCE: &str = r#"
        state = { polls = 0, started_with = false, hooks = "" }
        function start()
            state.started_with = mesh.service.has_consumers()
            mesh.service.set_poll_interval(INTERVAL)
        end
        function on_poll() state.polls += 1 end
        function on_demand(_, active)
            state.hooks = state.hooks .. (active and "+" or "-")
            if fail_hook then error("hook failed") end
        end
        function on_command_probe()
            return {
                ok = true,
                polls = state.polls,
                hooks = state.hooks,
                consumers = mesh.service.has_consumers(),
            }
        end
        function on_command_break_hook() fail_hook = true; return { ok = true } end
    "#;

    struct Provider {
        events: mpsc::UnboundedReceiver<BackendServiceEvent>,
        commands: mpsc::UnboundedSender<BackendServiceCommand>,
        task: tokio::task::JoinHandle<()>,
    }

    fn spawn(interval_ms: u64, demand: Option<tokio::sync::watch::Receiver<bool>>) -> Provider {
        spawn_source(SOURCE.replace("INTERVAL", &interval_ms.to_string()), demand)
    }

    fn spawn_source(
        source: String,
        demand: Option<tokio::sync::watch::Receiver<bool>>,
    ) -> Provider {
        spawn_with_storage(source, demand, None)
    }

    fn spawn_with_storage(
        source: String,
        demand: Option<tokio::sync::watch::Receiver<bool>>,
        storage: Option<BackendStorageSession>,
    ) -> Provider {
        let (events_tx, events) = mpsc::unbounded_channel();
        let (commands, command_rx) = mpsc::unbounded_channel();
        let identity = BackendIdentity::default();
        let task = tokio::spawn(spawn_backend_service_inner(
            "@test/demand".into(),
            "demand".into(),
            CapabilitySet::default(),
            BackendSettings::Fixed(serde_json::json!({})),
            source,
            None,
            BackendEventSender::Unbounded(events_tx),
            CommandSource::Unbounded(command_rx).into(),
            None,
            None,
            0,
            identity,
            Arc::new(std::sync::RwLock::new(identity)),
            demand,
            None,
            None,
            storage,
        ));
        Provider {
            events,
            commands,
            task,
        }
    }

    #[tokio::test]
    async fn replacement_polls_only_after_the_previous_storage_owner_stops() {
        let root = std::env::temp_dir().join(format!(
            "mesh-backend-handoff-{}-{}",
            std::process::id(),
            next_runtime_generation()
        ));
        let spawn = |source: &str, previous: Option<&BackendStorage>| {
            let (handle, session) = BackendStorage::prepare_in("@test/demand", previous, root.clone());
            (handle, spawn_with_storage(source.into(), None, Some(session)))
        };
        let (active, mut old) = spawn(r#"
            function start(self) self.storage.saved = 1 end
            function on_command_edit(self)
                self.storage.saved = 2
                return { ok = true }
            end
            function stop(self)
                task.sleep(5)
                self.storage.final = self.storage.saved
            end
        "#, None);
        active.commit();
        assert_eq!(old.call("edit").await["ok"], true);

        let source = r#"
            function start(self)
                state = { initial = self.storage.saved }
                self.storage.generation = 2
            end
            function on_poll(self)
                state = { final = self.storage.final or -1 }
            end
        "#;
        let (discarded, mut candidate) = spawn(source, Some(&active));
        assert_eq!(candidate.next_update("discarded candidate").await["initial"], 2);
        drop(discarded);
        candidate.stop().await;

        let (incoming, mut new) = spawn(source, Some(&active));
        assert_eq!(new.next_update("incoming candidate").await["initial"], 2);
        incoming.commit();
        old.stop().await;
        assert_eq!(new.next_update("first committed poll").await["final"], 2);
        new.stop().await;
        let (_, mut reader) = spawn(
            "function start(self) state = self.storage:snapshot() end",
            None,
        );
        assert_eq!(
            reader.next_update("reopened document").await,
            serde_json::json!({"saved": 2, "generation": 2, "final": 2})
        );
        reader.stop().await;
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn a_running_provider_writes_changed_storage_to_disk() {
        let root = std::env::temp_dir().join(format!(
            "mesh-backend-flush-{}-{}",
            std::process::id(),
            next_runtime_generation()
        ));
        let (events_tx, events) = mpsc::unbounded_channel();
        let (commands, command_rx) = mpsc::unbounded_channel();
        let (_settings_tx, settings) = tokio::sync::watch::channel(serde_json::json!({}));
        let mut ctx = BackendScriptContext::new_with_storage_root("@test/flush", root.clone());
        let task = tokio::spawn(async move {
            run_backend_service(
                &mut ctx,
                "@test/flush".into(),
                "flush".into(),
                "function start() end\n\
                 function on_command_note(self) self.storage.note = 'kept-note' return { ok = true } end"
                    .into(),
                BackendEventSender::Unbounded(events_tx),
                CommandSource::Unbounded(command_rx).into(),
                settings,
                0,
                Arc::new(std::sync::RwLock::new(BackendIdentity::default())),
                None,
                None,
            )
            .await;
        });
        let mut provider = Provider {
            events,
            commands,
            task,
        };
        assert_eq!(provider.call("note").await["ok"], true);

        fn contains(dir: &std::path::Path, text: &str) -> bool {
            std::fs::read_dir(dir).into_iter().flatten().flatten().any(|entry| {
                let path = entry.path();
                if path.is_dir() {
                    contains(&path, text)
                } else {
                    std::fs::read_to_string(path).is_ok_and(|content| content.contains(text))
                }
            })
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !contains(&root, "kept-note") {
            assert!(
                std::time::Instant::now() < deadline,
                "storage was not written while the provider runs"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        provider.stop().await;
        let _ = std::fs::remove_dir_all(root);
    }

    /// The same callback with and without a suspension before the bad state.
    fn bad_state_sources(source: &str) -> [String; 2] {
        ["", "task.sleep(1)"].map(|suspend| {
            source.replace("BAD_STATE", &format!(r#"{suspend} state = {{ text = "\xff" }}"#))
        })
    }

    #[tokio::test]
    async fn three_polls_with_a_bad_state_stop_the_provider() {
        for source in bad_state_sources(
            r#"
                state = { text = "good" }
                function start() mesh.service.set_poll_interval(50) end
                function on_poll() BAD_STATE end
            "#,
        ) {
            let mut provider = spawn_source(source.clone(), None);
            let mut counts = Vec::new();
            loop {
                match provider.next("the provider to fail").await {
                    BackendServiceEvent::CallbackFailed { stage, count, .. } => {
                        assert_eq!(stage, "poll", "{source}");
                        counts.push(count);
                    }
                    BackendServiceEvent::Failed { stage, .. } => {
                        assert_eq!(stage, "poll", "{source}");
                        break;
                    }
                    _ => {}
                }
            }
            assert_eq!(counts, [1, 2, 3], "{source}");
            provider.stop().await;
        }
    }

    #[tokio::test]
    async fn a_command_that_leaves_a_bad_state_reports_failure() {
        for source in bad_state_sources(
            r#"
                state = { text = "good" }
                function start() end
                function on_command_spoil() BAD_STATE return { ok = true } end
            "#,
        ) {
            let mut provider = spawn_source(source.clone(), None);
            let result = provider.call("spoil").await;
            assert_eq!(result["ok"], false, "{source}: {result}");
            assert_eq!(result["status"], "failed", "{source}: {result}");
            provider.stop().await;
        }
    }

    #[tokio::test]
    async fn a_suspended_start_with_a_bad_state_fails_to_initialize() {
        let mut provider = spawn_source(
            r#"function start() task.sleep(1); state = { text = "\xff" } end"#.into(),
            None,
        );
        let event = provider.next("the start result").await;
        assert!(
            matches!(event, BackendServiceEvent::InitFailed { .. }),
            "{event:?}"
        );
        provider.stop().await;
    }

    impl Provider {
        async fn call(&mut self, name: &str) -> JsonValue {
            let call_id = CallId::next();
            register_call(call_id, Duration::from_secs(5));
            self.commands
                .send(BackendServiceCommand {
                    call_id,
                    command: name.into(),
                    payload: serde_json::json!({}),
                    coalesce: false,
                })
                .unwrap();
            loop {
                if let BackendServiceEvent::CommandResult(result) = self.next(name).await {
                    return result.result;
                }
            }
        }

        async fn next(&mut self, reason: &str) -> BackendServiceEvent {
            tokio::time::timeout(Duration::from_secs(2), self.events.recv())
                .await
                .unwrap_or_else(|_| panic!("timed out waiting for {reason}"))
                .expect("event channel should stay open")
        }

        async fn next_update(&mut self, reason: &str) -> JsonValue {
            loop {
                if let BackendServiceEvent::Update(update) = self.next(reason).await {
                    return update.payload;
                }
            }
        }

        /// Every event published within `window`.
        async fn drain_for(&mut self, window: Duration) -> Vec<BackendServiceEvent> {
            let mut events = Vec::new();
            let deadline = tokio::time::Instant::now() + window;
            while let Ok(Some(event)) = tokio::time::timeout_at(deadline, self.events.recv()).await
            {
                events.push(event);
            }
            events
        }

        async fn stop(self) {
            drop(self.commands);
            let mut events = self.events;
            tokio::time::timeout(Duration::from_secs(2), async {
                while events.recv().await.is_some() {}
            })
            .await
            .expect("provider should stop");
            self.task.await.unwrap();
        }
    }

    fn polls(events: &[BackendServiceEvent]) -> Vec<i64> {
        events
            .iter()
            .filter_map(|event| match event {
                BackendServiceEvent::Update(update) => update.payload["polls"].as_i64(),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn rising_demand_refreshes_an_idle_provider_once() {
        let (demand, demand_rx) = tokio::sync::watch::channel(false);
        // The interval never elapses here, so every poll is a demand refresh.
        let mut provider = spawn(600_000, Some(demand_rx));
        let initial = provider.next_update("initial state").await;
        assert_eq!(initial["started_with"], false);
        assert_eq!(initial["polls"], 0, "no poll without consumers");
        assert!(polls(&provider.drain_for(Duration::from_millis(200)).await).is_empty());

        let probe = provider.call("probe").await;
        assert_eq!(probe["ok"], true, "commands run while idle");
        assert_eq!(probe["consumers"], false);
        assert_eq!(probe["hooks"], "");

        demand.send(true).unwrap();
        // The hook's own state change publishes first; the refresh follows.
        let refreshed = loop {
            let update = provider.next_update("refresh on rising demand").await;
            if update["polls"] != 0 {
                break update;
            }
            assert_eq!(update["hooks"], "+");
        };
        assert_eq!(refreshed["polls"], 1);
        assert_eq!(refreshed["hooks"], "+", "on_demand(true) runs once, before the poll");
        assert!(polls(&provider.drain_for(Duration::from_millis(200)).await).is_empty());
        assert_eq!(provider.call("probe").await["consumers"], true);
        provider.stop().await;
    }

    #[tokio::test]
    async fn falling_demand_stops_the_poll_tick() {
        let (demand, demand_rx) = tokio::sync::watch::channel(true);
        let mut provider = spawn(50, Some(demand_rx));
        while provider.next_update("a poll while demanded").await["polls"].as_u64() < Some(3) {}

        demand.send(false).unwrap();
        provider.drain_for(Duration::from_millis(100)).await;
        let idle = provider.drain_for(Duration::from_millis(300)).await;
        assert!(polls(&idle).is_empty(), "no poll after demand falls");
        let probe = provider.call("probe").await;
        assert_eq!(probe["consumers"], false);
        assert_eq!(probe["hooks"], "-");
        provider.stop().await;
    }

    #[tokio::test]
    async fn a_failing_demand_hook_is_reported_without_a_poll_strike() {
        let (demand, demand_rx) = tokio::sync::watch::channel(true);
        let mut provider = spawn(600_000, Some(demand_rx));
        provider.next_update("initial state").await;
        assert_eq!(provider.call("break_hook").await["ok"], true);
        for round in 0..4 {
            demand.send(round % 2 == 1).unwrap();
            let failure = loop {
                if let BackendServiceEvent::CallbackFailed { stage, count, .. } =
                    provider.next("hook failure").await
                {
                    break (stage, count);
                }
            };
            assert_eq!(failure, ("demand".to_string(), 1));
        }
        let events = provider.drain_for(Duration::from_millis(200)).await;
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, BackendServiceEvent::Failed { .. })),
            "hook failures never stop the provider"
        );
        assert_eq!(provider.call("probe").await["ok"], true);
        provider.stop().await;
    }

    #[tokio::test]
    async fn a_provider_that_did_not_opt_in_always_has_consumers_and_polls() {
        let mut provider = spawn(50, None);
        let initial = provider.next_update("initial state").await;
        assert_eq!(initial["started_with"], true);
        let events = provider.drain_for(Duration::from_millis(300)).await;
        assert!(polls(&events).len() >= 3);
        let probe = provider.call("probe").await;
        assert_eq!(probe["consumers"], true);
        assert_eq!(probe["hooks"], "");
        provider.stop().await;
    }

    /// Every helper answers with empty output, so `available` turns true with
    /// the first refresh.
    #[tokio::test]
    async fn bundled_network_details_provider_idles_until_a_consumer_arrives() {
        let source = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../../modules/backend/nmcli-network-details/src/main.luau"),
        )
        .unwrap();
        let source = format!(
            r#"local mesh = setmetatable({{
                exec = function() return {{ success = true, stdout = "", stderr = "" }} end,
            }}, {{ __index = mesh }})
            {source}"#
        );
        let (demand, demand_rx) = tokio::sync::watch::channel(false);
        let mut provider = spawn_source(source, Some(demand_rx));
        let initial = provider.next_update("initial state").await;
        assert_eq!(initial["available"], false, "start reads nothing without consumers");
        let idle = provider.drain_for(Duration::from_millis(300)).await;
        assert!(
            !idle
                .iter()
                .any(|event| matches!(event, BackendServiceEvent::Update(_))),
            "no refresh without consumers"
        );

        demand.send(true).unwrap();
        let refreshed = provider.next_update("refresh on demand").await;
        assert_eq!(refreshed["available"], true);
        provider.stop().await;
    }
}

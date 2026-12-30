use mesh_core_resources::{
    ResourceByteBudget, ResourceByteReservation, ResourcePreparationToken, resource_revision,
};
use mesh_core_resources::frame::{FrameObserver, LiveFrame, latest_frame};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use std::cell::{Cell, RefCell};
use crate::display_list::{DisplayPaintNode, RenderSourceKey};
use super::painter::NamedRenderPicture;
use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Weak;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

thread_local! {
    static PAINT_CONSUMER: RefCell<Option<Weak<ResourceConsumerState>>> = const { RefCell::new(None) };
    static PAINT_PARENT: RefCell<Option<Weak<ResourceConsumerState>>> = const { RefCell::new(None) };
    static FRAME_READS: Cell<u64> = const { Cell::new(0) };
}

/// Tracks completed resources requested while painting one component's targets.
/// Dropping the consumer releases its subscriptions without retaining the component.
#[derive(Default)]
struct ResourceConsumerState {
    ready: AtomicBool,
    pending: Option<AtomicUsize>,
    generation: AtomicU64,
    exports: OnceLock<Mutex<SurfaceExports>>,
}

static COMPLETION_GENERATION: AtomicU64 = AtomicU64::new(0);

impl FrameObserver for ResourceConsumerState {
    fn frame_changed(&self) {
        COMPLETION_GENERATION.fetch_add(1, Ordering::AcqRel);
        self.generation.fetch_add(1, Ordering::AcqRel);
        if !self.ready.swap(true, Ordering::AcqRel) {
            wake_after_completion();
        }
    }
}

/// Subscribe the painting component to one live frame replacement.
pub(crate) fn frame_for_paint(handle: &str) -> Option<Arc<LiveFrame>> {
    FRAME_READS.set(FRAME_READS.get().wrapping_add(1));
    let observer = PAINT_CONSUMER.with(|active| {
        active
            .borrow()
            .clone()
            .map(|consumer| -> Weak<dyn FrameObserver> { consumer })
    });
    latest_frame(handle, observer)
}

// A parent may sample a private live frame locally. Even an exported
// picture must never turn that frame into an unguarded child input.
pub(crate) fn frame_reads() -> u64 {
    FRAME_READS.get()
}

pub(crate) struct SurfaceExport {
    pub(crate) producer: Weak<DisplayPaintNode>,
    pub(crate) picture: NamedRenderPicture,
}

#[derive(Default)]
struct SurfaceExports {
    pictures: HashMap<RenderSourceKey, SurfaceExport>,
    revision: u64,
    generation: u64,
    children: Vec<Weak<ResourceConsumerState>>,
}

pub(crate) fn publish_surface_exports(pictures: HashMap<RenderSourceKey, SurfaceExport>) {
    let Some(owner) = PAINT_CONSUMER.with(|active| active.borrow().as_ref()?.upgrade()) else {
        return;
    };
    if pictures.is_empty() && owner.exports.get().is_none() {
        return;
    }
    let mut exports = owner.exports.get_or_init(Default::default)
        .lock().unwrap_or_else(|error| error.into_inner());
    let revision = resource_revision();
    let generation = owner.generation.load(Ordering::Acquire);
    if exports.pictures.len() == pictures.len()
        && (pictures.is_empty() || (exports.revision, exports.generation) == (revision, generation)
            && pictures.iter().all(|(key, current)| {
                exports.pictures.get(key).is_some_and(|previous| {
                    previous.producer.ptr_eq(&current.producer)
                        && previous.picture.bounds == current.picture.bounds
                })
            }))
    {
        return;
    }
    exports.revision = revision;
    exports.generation = generation;
    exports.pictures = pictures;
    let children = std::mem::take(&mut exports.children);
    drop(exports);
    for child in children.iter().filter_map(Weak::upgrade) {
        child.frame_changed();
    }
}

pub(crate) fn parent_picture(key: &RenderSourceKey) -> Option<NamedRenderPicture> {
    if !key.name.starts_with("shared:") {
        return None;
    }
    let parent = PAINT_PARENT.with(|active| active.borrow().as_ref()?.upgrade())?;
    let child = PAINT_CONSUMER.with(|active| active.borrow().clone())?;
    let mut exports = parent.exports.get_or_init(Default::default)
        .lock().unwrap_or_else(|error| error.into_inner());
    exports.children.retain(|entry| entry.strong_count() > 0);
    if !exports.children.iter().any(|entry| entry.ptr_eq(&child)) {
        exports.children.push(child);
    }
    if exports.revision != resource_revision() {
        return None;
    }
    Some(exports.pictures.get(key)?.picture.clone())
}

#[derive(Clone)]
pub(crate) struct ResourceCompletionSnapshot {
    consumer: Option<Arc<ResourceConsumerState>>,
    generation: u64,
}

impl ResourceCompletionSnapshot {
    pub(crate) fn pending_requests(&self) -> Option<usize> {
        let pending = self.consumer.as_ref()?.pending.as_ref()?;
        Some(pending.load(Ordering::Acquire))
    }
}

impl PartialEq for ResourceCompletionSnapshot {
    fn eq(&self, other: &Self) -> bool {
        self.generation == other.generation
            && match (&self.consumer, &other.consumer) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
    }
}
impl Eq for ResourceCompletionSnapshot {}

pub(crate) fn completion_snapshot() -> ResourceCompletionSnapshot {
    let consumer = PAINT_CONSUMER.with(|active| active.borrow().as_ref().and_then(Weak::upgrade));
    let generation = consumer.as_ref().map_or_else(
        || COMPLETION_GENERATION.load(Ordering::Acquire),
        |state| state.generation.load(Ordering::Acquire),
    );
    ResourceCompletionSnapshot {
        consumer,
        generation,
    }
}

#[derive(Default)]
pub struct ResourcePaintConsumer(Arc<ResourceConsumerState>);

impl ResourcePaintConsumer {
    /// An instance-scoped audience for restricted frame channels. Cloning the
    /// handle string never transfers permission to another paint target.
    pub fn frame_audience(&self) -> Weak<dyn FrameObserver> {
        Arc::downgrade(&self.0) as Weak<dyn FrameObserver>
    }

    /// Create a consumer that counts outstanding distinct resource requests.
    pub fn with_pending_tracking() -> Self {
        Self(Arc::new(ResourceConsumerState {
            ready: AtomicBool::new(false),
            pending: Some(AtomicUsize::new(0)),
            generation: AtomicU64::new(0),
            exports: OnceLock::new(),
        }))
    }

    /// Outstanding requests, or `None` when tracking was not enabled.
    /// A zero count does not rule out more requests on the next repaint.
    pub fn pending_requests(&self) -> Option<usize> {
        self.0
            .pending
            .as_ref()
            .map(|pending| pending.load(Ordering::Acquire))
    }

    /// Attribute resource requests in this scope to this consumer. Nested scopes
    /// restore the previous consumer when their guard is dropped.
    pub fn enter(&self) -> ResourcePaintScope {
        ResourcePaintScope(
            PAINT_CONSUMER.with(|active| active.replace(Some(Arc::downgrade(&self.0)))),
            PAINT_PARENT.with(|active| active.take()),
            std::marker::PhantomData,
        )
    }

    /// Allow a child of this component to read its parent's explicit shared
    /// render targets. Frame subscriptions and capture audiences stay separate.
    pub fn enter_child_of(&self, parent: &Self) -> ResourcePaintScope {
        let scope = self.enter();
        PAINT_PARENT.with(|active| active.replace(Some(Arc::downgrade(&parent.0))));
        scope
    }

    /// Count one request against this consumer until the guard is dropped,
    /// as a paint that queued a resource job does. For tests of hosts that
    /// read [`Self::pending_requests`].
    #[doc(hidden)]
    pub fn hold_pending_request(&self) -> PendingResourceRequest {
        let _scope = self.enter();
        let mut waiters = ResourceWaiters::default();
        waiters.subscribe_current();
        PendingResourceRequest(waiters)
    }

    pub fn is_ready(&self) -> bool {
        self.0.ready.load(Ordering::Acquire)
    }

    /// Consume the repaint request coalesced from this consumer's finished loads.
    pub fn take_ready(&self) -> bool {
        self.0.ready.swap(false, Ordering::AcqRel)
    }
}

#[doc(hidden)]
#[must_use = "the request is outstanding only while the guard lives"]
pub struct PendingResourceRequest(#[allow(dead_code)] ResourceWaiters);

#[must_use = "keep the resource paint scope alive while painting"]
pub struct ResourcePaintScope(
    Option<Weak<ResourceConsumerState>>,
    Option<Weak<ResourceConsumerState>>,
    std::marker::PhantomData<std::rc::Rc<()>>,
);

impl Drop for ResourcePaintScope {
    fn drop(&mut self) {
        PAINT_CONSUMER.with(|active| active.replace(self.0.take()));
        PAINT_PARENT.with(|active| active.replace(self.1.take()));
    }
}

#[derive(Default)]
pub(crate) struct ResourceWaiters(Vec<Weak<ResourceConsumerState>>);

impl ResourceWaiters {
    fn subscribe_current(&mut self) {
        PAINT_CONSUMER.with(|active| {
            if let Some(consumer) = active.borrow().as_ref() {
                self.0.retain(|waiter| waiter.strong_count() > 0);
                if !self.0.iter().any(|waiter| waiter.ptr_eq(consumer)) {
                    if let Some(state) = consumer.upgrade() {
                        if let Some(pending) = &state.pending {
                            pending.fetch_add(1, Ordering::AcqRel);
                        }
                        self.0.push(consumer.clone());
                    }
                }
            }
        });
    }

    pub(crate) fn notify(mut self) {
        COMPLETION_GENERATION.fetch_add(1, Ordering::AcqRel);
        for consumer in self.0.drain(..).filter_map(|waiter| waiter.upgrade()) {
            consumer.generation.fetch_add(1, Ordering::AcqRel);
            if let Some(pending) = &consumer.pending {
                pending.fetch_sub(1, Ordering::AcqRel);
            }
            consumer.ready.store(true, Ordering::Release);
        }
    }
}

impl ResourceWaiters {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Drop for ResourceWaiters {
    fn drop(&mut self) {
        for consumer in self.0.iter().filter_map(|waiter| waiter.upgrade()) {
            if let Some(pending) = &consumer.pending {
                pending.fetch_sub(1, Ordering::AcqRel);
            }
        }
    }
}

/// Consumers that painted a resource's absence. They wait for no job, so
/// they are not counted as pending; one that turns up later repaints them.
#[derive(Default)]
pub(crate) struct ResourceWatchers(Vec<Weak<ResourceConsumerState>>);

impl ResourceWatchers {
    pub(crate) fn watch_current(&mut self) {
        PAINT_CONSUMER.with(|active| {
            if let Some(consumer) = active.borrow().as_ref()
                && !self.0.iter().any(|watcher| watcher.ptr_eq(consumer))
            {
                self.0.retain(|watcher| watcher.strong_count() > 0);
                self.0.push(consumer.clone());
            }
        });
    }

    pub(crate) fn notify(self) {
        COMPLETION_GENERATION.fetch_add(1, Ordering::AcqRel);
        for consumer in self.0.iter().filter_map(Weak::upgrade) {
            consumer.generation.fetch_add(1, Ordering::AcqRel);
            consumer.ready.store(true, Ordering::Release);
        }
    }
}

pub(crate) struct PendingResourceConsumers<K>(HashMap<K, ResourceWaiters>);

impl<K> Default for PendingResourceConsumers<K> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

impl<K: Eq + Hash> PendingResourceConsumers<K> {
    pub(crate) fn insert(&mut self, key: K) -> bool {
        let new = !self.0.contains_key(&key);
        self.0.entry(key).or_default().subscribe_current();
        new
    }

    pub(crate) fn remove(&mut self, key: &K) -> ResourceWaiters {
        self.0.remove(key).unwrap_or_default()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    #[cfg_attr(test, allow(dead_code))]
    pub(crate) fn contains(&self, key: &K) -> bool {
        self.0.contains_key(key)
    }
}

const RESOURCE_BROKER_QUEUE_CAPACITY: usize = 128;
const RESOURCE_BROKER_MAX_BYTES: usize = 64 * 1024 * 1024;

type ResourceWork = Box<dyn FnOnce(ResourceBrokerContext) + Send + 'static>;
type ResourceCancellation = Box<dyn FnOnce(ResourceByteReservation) + Send + 'static>;

type CompletionWaker = Arc<dyn Fn() + Send + Sync>;

static COMPLETION_WAKER: RwLock<Option<CompletionWaker>> = RwLock::new(None);

/// Install the callback the resource worker runs after each job settles,
/// whether it produced a result or was cancelled. The shell passes its loop
/// wake so it can sleep until a result is ready instead of polling. `None`
/// removes it.
pub fn set_resource_completion_waker(waker: Option<CompletionWaker>) {
    *COMPLETION_WAKER
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = waker;
}

/// Whether a completion waker is installed, so a scheduler knows that pending
/// resource work will wake it.
pub fn resource_completion_waker_installed() -> bool {
    COMPLETION_WAKER
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .is_some()
}

fn wake_after_completion() {
    let waker = COMPLETION_WAKER
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    if let Some(waker) = waker {
        waker();
    }
}

struct ResourceJob {
    generation: u64,
    token: ResourcePreparationToken,
    reservation: ResourceByteReservation,
    work: ResourceWork,
    cancellation: ResourceCancellation,
}

struct ActiveGeneration {
    generation: u64,
    token: ResourcePreparationToken,
}

struct ResourceBrokerState {
    active: Mutex<ActiveGeneration>,
    budget: ResourceByteBudget,
    /// Jobs accepted but not yet settled. A rejected submission with work in
    /// flight is retried after the next completion; with none, it never would be.
    in_flight: AtomicUsize,
    /// Consumers whose requests were rejected while work was in flight. The
    /// next settled job repaints them so they resubmit.
    rejected: Mutex<ResourceWaiters>,
}

/// Shared execution and admission boundary for derived render resources.
///
/// Icon images and font glyphs keep separate typed result queues because their
/// caches and handoff semantics differ, but all blocking preparation enters
/// this one bounded queue. The broker owns the generation token and byte
/// reservation until a worker hands a result back to its typed consumer.
#[derive(Clone)]
pub(crate) struct ResourceBroker {
    state: Arc<ResourceBrokerState>,
    sender: SyncSender<ResourceJob>,
}

pub(crate) struct ResourceBrokerContext {
    state: Arc<ResourceBrokerState>,
    generation: u64,
    token: ResourcePreparationToken,
    reservation: Option<ResourceByteReservation>,
    cancellation: Option<ResourceCancellation>,
}

impl ResourceBrokerContext {
    pub(crate) fn is_current(&self) -> bool {
        is_current_generation(&self.state, self.generation, &self.token)
    }

    pub(crate) fn into_reservation(mut self) -> ResourceByteReservation {
        self.cancellation.take();
        self.reservation
            .take()
            .expect("resource broker context reservation is available once")
    }
}

impl Drop for ResourceBrokerContext {
    fn drop(&mut self) {
        if let (Some(reservation), Some(cancellation)) =
            (self.reservation.take(), self.cancellation.take())
        {
            cancellation(reservation);
        }
    }
}

impl ResourceBroker {
    fn new() -> Option<Self> {
        let state = Arc::new(ResourceBrokerState {
            active: Mutex::new(ActiveGeneration {
                generation: resource_revision(),
                token: ResourcePreparationToken::new(),
            }),
            budget: ResourceByteBudget::new(RESOURCE_BROKER_MAX_BYTES),
            in_flight: AtomicUsize::new(0),
            rejected: Mutex::new(ResourceWaiters::default()),
        });
        let (sender, receiver) = mpsc::sync_channel(RESOURCE_BROKER_QUEUE_CAPACITY);
        let worker_state = Arc::clone(&state);
        std::thread::Builder::new()
            .name("mesh-render-resource".into())
            .spawn(move || resource_worker(worker_state, receiver))
            .ok()?;
        Some(Self { state, sender })
    }

    pub(crate) fn global() -> Option<&'static Self> {
        static BROKER: OnceLock<Option<ResourceBroker>> = OnceLock::new();
        BROKER.get_or_init(Self::new).as_ref()
    }

    pub(crate) fn submit(
        &self,
        bytes: usize,
        work: impl FnOnce(ResourceBrokerContext) + Send + 'static,
        cancellation: impl FnOnce(ResourceByteReservation) + Send + 'static,
    ) -> Option<bool> {
        let active = self.refresh_generation();
        let Some(reservation) = self.state.budget.try_reserve(bytes) else {
            return Some(false);
        };
        let job = ResourceJob {
            generation: active.generation,
            token: active.token,
            reservation,
            work: Box::new(work),
            cancellation: Box::new(cancellation),
        };
        self.state.in_flight.fetch_add(1, Ordering::AcqRel);
        match self.sender.try_send(job) {
            Ok(()) => Some(true),
            Err(error) => {
                self.state.in_flight.fetch_sub(1, Ordering::AcqRel);
                match error {
                    mpsc::TrySendError::Full(_) => Some(false),
                    mpsc::TrySendError::Disconnected(_) => None,
                }
            }
        }
    }

    /// After a rejected [`submit`](Self::submit), subscribe the painting
    /// consumer to the next settled job so it repaints and resubmits. Returns
    /// `false` when nothing is in flight to wake it; the caller must then
    /// prepare the resource itself or accept that it stays unpainted.
    pub(crate) fn retry_after_next_completion(&self) -> bool {
        let mut rejected = self
            .state
            .rejected
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.state.in_flight.load(Ordering::Acquire) == 0 {
            return false;
        }
        rejected.subscribe_current();
        true
    }

    fn refresh_generation(&self) -> ActiveGeneration {
        let generation = resource_revision();
        let mut active = self
            .state
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if active.generation != generation {
            active.token.cancel();
            active.generation = generation;
            active.token = ResourcePreparationToken::new();
        }
        ActiveGeneration {
            generation: active.generation,
            token: active.token.clone(),
        }
    }
}

fn is_current_generation(
    state: &ResourceBrokerState,
    generation: u64,
    token: &ResourcePreparationToken,
) -> bool {
    let current_generation = resource_revision();
    let active = state
        .active
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if active.generation != current_generation {
        active.token.cancel();
        return false;
    }
    active.generation == generation && !token.is_cancelled()
}

fn resource_worker(state: Arc<ResourceBrokerState>, receiver: mpsc::Receiver<ResourceJob>) {
    while let Ok(job) = receiver.recv() {
        let ResourceJob {
            generation,
            token,
            reservation,
            work,
            cancellation,
        } = job;
        if !is_current_generation(&state, generation, &token) {
            cancellation(reservation);
            settle_job(&state);
            continue;
        }
        let context = ResourceBrokerContext {
            state: Arc::clone(&state),
            generation,
            token,
            reservation: Some(reservation),
            cancellation: Some(cancellation),
        };
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(context)));
        settle_job(&state);
    }
}

fn settle_job(state: &ResourceBrokerState) {
    let rejected = {
        let mut rejected = state
            .rejected
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.in_flight.fetch_sub(1, Ordering::AcqRel);
        std::mem::take(&mut *rejected)
    };
    if !rejected.0.is_empty() {
        rejected.notify();
    }
    wake_after_completion();
}

#[cfg(test)]
mod tests {

    #[test]
    #[ignore = "release-only resource completion fanout profile"]
    fn resource_completion_fanout_profile() {
        let track_pending = std::env::var_os("MESH_PROFILE_RESOURCE_PENDING").is_some();
        let consumers: Vec<_> = (0..32)
            .map(|_| {
                if track_pending {
                    super::ResourcePaintConsumer::with_pending_tracking()
                } else {
                    super::ResourcePaintConsumer::default()
                }
            })
            .collect();
        let mut requests = 0;
        let started = std::time::Instant::now();
        for _ in 0..1000 {
            let mut pending = super::PendingResourceConsumers::default();
            for resource in 0..8 {
                for consumer in &consumers[..2] {
                    let _scope = consumer.enter();
                    pending.insert(resource);
                }
            }
            for resource in 0..8 {
                pending.remove(&resource).notify();
            }
            requests += consumers
                .iter()
                .filter(|consumer| consumer.take_ready())
                .count();
        }
        eprintln!(
            "32 components, 8 shared loads/batch, 1000 batches: {requests} requesting-component repaints vs 32000 broadcast repaints; {:?}",
            started.elapsed()
        );
        assert_eq!(requests, 2000);
        println!(
            "MESH_PERF metric=resource_completion_repaint_fraction value={:.4}",
            requests as f64 / 32000.0
        );
    }
    #[test]
    fn resource_completions_notify_only_requesting_consumers() {
        let first = super::ResourcePaintConsumer::default();
        let second = super::ResourcePaintConsumer::default();
        let unrelated = super::ResourcePaintConsumer::default();
        let dropped = super::ResourcePaintConsumer::default();
        let mut pending = super::PendingResourceConsumers::default();
        {
            let _scope = first.enter();
            assert!(pending.insert("shared"));
            assert!(!pending.insert("shared"));
            {
                let _nested = second.enter();
                assert!(!pending.insert("shared"));
                assert!(pending.insert("second-only"));
            }
            assert!(pending.insert("first-only"));
        }
        {
            let _scope = dropped.enter();
            pending.insert("shared");
        }
        let first_before = {
            let _scope = first.enter();
            super::completion_snapshot()
        };
        let unrelated_before = {
            let _scope = unrelated.enter();
            super::completion_snapshot()
        };
        let fallback_before = super::completion_snapshot();
        drop(dropped);
        assert_eq!(pending.0["shared"].0.len(), 3);
        pending.remove(&"shared").notify();
        assert!(
            first_before != {
                let _scope = first.enter();
                super::completion_snapshot()
            }
        );
        assert!(
            unrelated_before == {
                let _scope = unrelated.enter();
                super::completion_snapshot()
            }
        );
        assert!(fallback_before != super::completion_snapshot());
        assert!(first.take_ready());
        assert!(second.take_ready());
        assert!(!unrelated.take_ready());
        assert!(!first.take_ready());
        pending.remove(&"first-only").notify();
        assert!(first.take_ready());
        assert!(!second.take_ready());
        pending.remove(&"second-only").notify();
        assert!(second.take_ready());
        assert!(!first.take_ready());
    }

    #[test]
    fn pending_resource_tracking_counts_distinct_requests_and_cancellation() {
        let tracked = super::ResourcePaintConsumer::with_pending_tracking();
        let untracked = super::ResourcePaintConsumer::default();
        let mut pending = super::PendingResourceConsumers::default();
        {
            let _scope = tracked.enter();
            pending.insert("first");
            pending.insert("first");
            pending.insert("second");
        }
        assert_eq!(tracked.pending_requests(), Some(2));
        assert_eq!(untracked.pending_requests(), None);
        pending.remove(&"first").notify();
        assert_eq!(tracked.pending_requests(), Some(1));
        assert!(tracked.take_ready());
        drop(pending);
        assert_eq!(tracked.pending_requests(), Some(0));
    }

    use super::*;
    use std::time::Duration;

    #[test]
    fn broker_shares_one_byte_budget_across_queued_work() {
        let broker = ResourceBroker::new().expect("test worker should start");
        let (started_sender, started_receiver) = mpsc::sync_channel(1);
        let (release_sender, release_receiver) = mpsc::sync_channel(1);
        let (finished_sender, finished_receiver) = mpsc::sync_channel(1);

        assert_eq!(
            broker.submit(
                RESOURCE_BROKER_MAX_BYTES,
                move |context| {
                    started_sender.send(()).unwrap();
                    release_receiver.recv().unwrap();
                    drop(context.into_reservation());
                    finished_sender.send(()).unwrap();
                },
                |_reservation| {},
            ),
            Some(true)
        );
        started_receiver
            .recv_timeout(Duration::from_secs(1))
            .expect("broker worker did not start");

        assert_eq!(
            broker.submit(1, |_context| {}, |_reservation| {}),
            Some(false),
            "icon and glyph work must draw from one shared budget"
        );

        release_sender.send(()).unwrap();
        finished_receiver
            .recv_timeout(Duration::from_secs(1))
            .expect("broker worker did not finish");
    }

    #[test]
    fn rejected_requests_repaint_after_the_next_settled_job() {
        let _guard = crate::resource_state_test_lock();
        let broker = ResourceBroker::new().expect("test worker should start");
        let consumer = super::ResourcePaintConsumer::with_pending_tracking();
        {
            let _scope = consumer.enter();
            assert!(
                !broker.retry_after_next_completion(),
                "with nothing in flight no completion would wake the consumer"
            );
        }

        let (started_sender, started_receiver) = mpsc::sync_channel(1);
        let (release_sender, release_receiver) = mpsc::sync_channel(1);
        assert_eq!(
            broker.submit(
                RESOURCE_BROKER_MAX_BYTES,
                move |context| {
                    started_sender.send(()).unwrap();
                    release_receiver.recv().unwrap();
                    drop(context.into_reservation());
                },
                |_reservation| {},
            ),
            Some(true)
        );
        started_receiver
            .recv_timeout(Duration::from_secs(1))
            .expect("broker worker did not start");
        assert_eq!(
            broker.submit(1, |_context| {}, |_reservation| {}),
            Some(false)
        );
        {
            let _scope = consumer.enter();
            assert!(broker.retry_after_next_completion());
        }
        assert_eq!(consumer.pending_requests(), Some(1));
        assert!(!consumer.is_ready());

        release_sender.send(()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while !consumer.is_ready() {
            assert!(
                std::time::Instant::now() < deadline,
                "the settled job must repaint the rejected consumer"
            );
            std::thread::yield_now();
        }
        assert_eq!(consumer.pending_requests(), Some(0));
        assert!(consumer.take_ready());
    }

    #[test]
    fn broker_turns_worker_panics_into_typed_cancellation_and_keeps_running() {
        let broker = ResourceBroker::new().expect("test worker should start");
        let (cancelled_sender, cancelled_receiver) = mpsc::sync_channel(1);
        assert_eq!(
            broker.submit(
                1,
                |_context| panic!("test render resource panic"),
                move |reservation| {
                    drop(reservation);
                    cancelled_sender.send(()).unwrap();
                },
            ),
            Some(true)
        );
        cancelled_receiver
            .recv_timeout(Duration::from_secs(1))
            .expect("worker panic did not invoke cancellation");

        let (finished_sender, finished_receiver) = mpsc::sync_channel(1);
        assert_eq!(
            broker.submit(
                1,
                move |context| {
                    drop(context.into_reservation());
                    finished_sender.send(()).unwrap();
                },
                |_reservation| panic!("healthy follow-up work was cancelled"),
            ),
            Some(true)
        );
        finished_receiver
            .recv_timeout(Duration::from_secs(1))
            .expect("broker worker did not recover after a panic");
    }
}

//! The single resource policy used by every Luau realm.
//!
//! `mlua` owns the interpreter, but it does not know about MESH host queues,
//! storage, or subprocesses.  This module keeps those limits beside the Luau
//! sandbox and exposes one small broker to the frontend and backend adapters.

use mesh_core_runtime::SandboxConfig;
use mlua::{Compiler, Lua, VmState};
use std::cell::{Cell, RefCell};
use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

/// Soft per-context heap ceiling as a fraction of the shared realm's VM-wide
/// `memory_limit`, so one leaking component trips its local budget before
/// exhausting the shared VM for unrelated components.
const CONTEXT_HEAP_LIMIT_DIVISOR: u64 = 4;
const MAX_CONTEXT_HEAP_LIMIT: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceKind {
    Instruction,
    FrameTime,
    Memory,
    Output,
    Queue,
    Event,
    ChildProcess,
    Aggregate,
}

impl ResourceKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Instruction => "instruction",
            Self::FrameTime => "frame-time",
            Self::Memory => "memory",
            Self::Output => "output",
            Self::Queue => "queue",
            Self::Event => "event",
            Self::ChildProcess => "child-process",
            Self::Aggregate => "aggregate",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceLimit {
    pub kind: ResourceKind,
    pub limit: u64,
}

impl std::fmt::Display for ResourceLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "sandbox {} budget exceeded (limit {})",
            self.kind.as_str(),
            self.limit
        )
    }
}

impl std::error::Error for ResourceLimit {}

/// Point-in-time snapshot of one frontend context's resource counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextBudgetCounters {
    /// Exclusive callback thread time since profiling was enabled.
    pub cpu_us: Option<u64>,
    pub instructions_executed: u64,
    pub attributed_heap_bytes: u64,
    pub heap_limit: u64,
    pub aggregate_in_use: u64,
    pub queued_items: u64,
    pub queued_output_bytes: u64,
    pub events: u64,
}

#[derive(Debug)]
struct ResourceCounters {
    callback_output: AtomicU64,
    queued_items: AtomicU64,
    queued_output: AtomicU64,
    events: AtomicU64,
    aggregate: AtomicU64,
    active_children: AtomicU64,
    callback_depth: AtomicU32,
    remaining_instructions: AtomicU64,
    profiling: AtomicBool,
    cpu_us: AtomicU64,
    instructions_executed: AtomicU64,
    attributed_heap_bytes: AtomicU64,
    /// Earliest coarse wall time at which this window could exhaust its CPU budget.
    frame_check_after: AtomicU64,
    frame_cpu_start: AtomicU64,
    /// Frame time banked from windows that already ended, in microseconds.
    frame_accumulated_us: AtomicU64,
    frame_pause_depth: AtomicU32,
}

impl Default for ResourceCounters {
    fn default() -> Self {
        Self {
            callback_output: AtomicU64::new(0),
            queued_items: AtomicU64::new(0),
            queued_output: AtomicU64::new(0),
            events: AtomicU64::new(0),
            aggregate: AtomicU64::new(0),
            active_children: AtomicU64::new(0),
            callback_depth: AtomicU32::new(0),
            remaining_instructions: AtomicU64::new(0),
            profiling: AtomicBool::new(false),
            cpu_us: AtomicU64::new(0),
            instructions_executed: AtomicU64::new(0),
            attributed_heap_bytes: AtomicU64::new(0),
            frame_check_after: AtomicU64::new(FRAME_CLOCK_PAUSED),
            frame_cpu_start: AtomicU64::new(0),
            frame_accumulated_us: AtomicU64::new(0),
            frame_pause_depth: AtomicU32::new(0),
        }
    }
}

/// The heap that the contexts of one realm share.
#[derive(Debug, Default)]
struct RealmHeap {
    /// Bytes in use before any context ran.
    baseline: AtomicU64,
    contexts: Mutex<Vec<Weak<ResourceCounters>>>,
}

impl RealmHeap {
    /// Collection credits the bytes it frees to the context running at that
    /// moment, so the attributed totals drift above what is in use. Shrink
    /// them in proportion until they add up to `live` bytes.
    fn reconcile(&self, live: u64) {
        let mut contexts = self.contexts.lock().unwrap();
        contexts.retain(|context| context.strong_count() > 0);
        let contexts: Vec<_> = contexts.iter().filter_map(Weak::upgrade).collect();
        let attributed =
            |context: &Arc<ResourceCounters>| context.attributed_heap_bytes.load(Ordering::Acquire);
        let total: u64 = contexts.iter().map(attributed).sum();
        if total <= live {
            return;
        }
        for context in &contexts {
            let share = u128::from(attributed(context)) * u128::from(live) / u128::from(total);
            context
                .attributed_heap_bytes
                .store(share as u64, Ordering::Release);
        }
    }
}

/// A cloneable broker for resources owned by one Luau realm.
#[derive(Debug, Clone)]
pub(crate) struct ResourceBudget {
    config: SandboxConfig,
    counters: Arc<ResourceCounters>,
    /// Set for a context that shares its realm with others.
    realm_heap: Option<Arc<RealmHeap>>,
}

impl ResourceBudget {
    pub(crate) fn new(config: SandboxConfig) -> Self {
        Self {
            config,
            counters: Arc::new(ResourceCounters::default()),
            realm_heap: None,
        }
    }

    pub(crate) fn config(&self) -> &SandboxConfig {
        &self.config
    }

    pub(crate) fn output_limit(&self) -> u64 {
        self.config.output_budget
    }

    pub(crate) fn validate_json(
        &self,
        value: &serde_json::Value,
        label: &str,
    ) -> Result<usize, ResourceLimit> {
        mesh_core_runtime::validate_json(
            value,
            self.config.json_max_bytes as usize,
            self.config.json_max_depth as usize,
            label,
        )
        .map_err(|_| ResourceLimit {
            kind: ResourceKind::Output,
            limit: self.config.json_max_bytes,
        })
    }

    pub(crate) fn child_process_timeout(&self) -> Duration {
        Duration::from_millis(self.config.child_process_timeout_ms)
    }

    pub(crate) fn identity(&self) -> usize {
        Arc::as_ptr(&self.counters) as usize
    }

    pub(crate) fn same_counters(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.counters, &other.counters)
    }

    pub(crate) fn attributed_heap_bytes(&self) -> u64 {
        self.counters.attributed_heap_bytes.load(Ordering::Acquire)
    }

    pub(crate) fn heap_limit(&self) -> u64 {
        self.config.memory_limit
    }

    pub(crate) fn instructions_executed(&self) -> u64 {
        self.counters.instructions_executed.load(Ordering::Acquire)
    }

    pub(crate) fn set_profiling(&self, enabled: bool) {
        if enabled && !self.counters.profiling.load(Ordering::Acquire) {
            self.counters.cpu_us.store(0, Ordering::Release);
        }
        self.counters.profiling.store(enabled, Ordering::Release);
    }

    pub(crate) fn snapshot(&self) -> ContextBudgetCounters {
        ContextBudgetCounters {
            cpu_us: self.counters.profiling.load(Ordering::Acquire)
                .then(|| self.counters.cpu_us.load(Ordering::Acquire)),
            instructions_executed: self.instructions_executed(),
            attributed_heap_bytes: self.attributed_heap_bytes(),
            heap_limit: self.heap_limit(),
            aggregate_in_use: self.counters.aggregate.load(Ordering::Acquire),
            queued_items: self.counters.queued_items.load(Ordering::Acquire),
            queued_output_bytes: self.counters.queued_output.load(Ordering::Acquire),
            events: self.counters.events.load(Ordering::Acquire),
        }
    }

    pub(crate) fn reset_attributed_heap(&self) {
        self.counters
            .attributed_heap_bytes
            .store(0, Ordering::Release);
    }

    /// Apply a signed `lua.used_memory()` delta to this budget's attributed
    /// heap counter, clamping at zero on net GC drops.
    pub(crate) fn apply_heap_delta(&self, delta: i64) {
        if delta == 0 {
            return;
        }
        let _ = self.counters.attributed_heap_bytes.fetch_update(
            Ordering::AcqRel,
            Ordering::Acquire,
            |current| {
                Some(if delta >= 0 {
                    current.saturating_add(delta as u64)
                } else {
                    current.saturating_sub(delta.unsigned_abs())
                })
            },
        );
    }

    pub(crate) fn check_heap_limit(&self) -> Result<(), ResourceLimit> {
        let limit = self.config.memory_limit;
        if self.attributed_heap_bytes() > limit {
            Err(ResourceLimit {
                kind: ResourceKind::Memory,
                limit,
            })
        } else {
            Ok(())
        }
    }

    /// Check the heap ceiling, collecting garbage before reporting it as
    /// exceeded: only memory a context still holds counts against it.
    fn check_live_heap_limit(&self, lua: &Lua) -> Result<(), ResourceLimit> {
        if self.check_heap_limit().is_ok() {
            return Ok(());
        }
        let before = lua.used_memory();
        crate::pool::collect_realm(lua);
        let live = lua.used_memory();
        self.apply_heap_delta(live as i64 - before as i64);
        if let Some(realm) = &self.realm_heap {
            ACTIVE_BUDGET_STACK.with(|stack| {
                for frame in stack.borrow_mut().iter_mut() {
                    let shares_realm = frame
                        .budget
                        .realm_heap
                        .as_ref()
                        .is_some_and(|other| Arc::ptr_eq(other, realm));
                    if shares_realm && frame.heap_cursor.is_some() {
                        frame.heap_cursor = Some(live);
                    }
                }
            });
            realm.reconcile((live as u64).saturating_sub(realm.baseline.load(Ordering::Acquire)));
        }
        self.check_heap_limit()
    }

    fn enter_callback_window(&self) -> u32 {
        let previous = self.counters.callback_depth.fetch_add(1, Ordering::AcqRel);
        if previous == 0 {
            self.counters.callback_output.store(0, Ordering::Release);
            self.counters
                .remaining_instructions
                .store(self.config.instruction_budget, Ordering::Release);
            self.counters
                .frame_accumulated_us
                .store(0, Ordering::Release);
            self.counters.frame_pause_depth.store(0, Ordering::Release);
            self.open_frame_window(0);
        }
        previous
    }

    fn leave_callback_window(&self) {
        if self.counters.callback_depth.fetch_sub(1, Ordering::AcqRel) == 1 {
            let callback_output = self.counters.callback_output.swap(0, Ordering::AcqRel);
            self.release_aggregate(callback_output);
        }
    }

    pub(crate) fn begin_callback(&self) -> ExecutionGuard {
        let previous_depth = self.enter_callback_window();
        let realm_id = self.identity();
        let frame_id = push_active_frame(realm_id, self.clone(), None, previous_depth, None);
        ExecutionGuard {
            frame_id,
            realm_id,
            budget: self.clone(),
            realm_backstop: None,
            lua: None,
            _thread_bound: PhantomData,
        }
    }

    /// Begin a per-context callback on a shared thread-local Luau realm,
    /// tracking this context's instruction/time/heap counters while keeping
    /// `realm_backstop` active as the VM-wide backstop.
    pub(crate) fn begin_context_callback(
        &self,
        realm_backstop: &ResourceBudget,
        lua: &Lua,
    ) -> ExecutionGuard {
        let now_mem = lua.used_memory();
        let separate_backstop = !self.same_counters(realm_backstop);
        if separate_backstop {
            realm_backstop.enter_callback_window();
        }
        let previous_depth = self.enter_callback_window();
        let realm_id = realm_backstop.identity();
        let frame_id = push_active_frame(
            realm_id,
            self.clone(),
            separate_backstop.then(|| realm_backstop.clone()),
            previous_depth,
            Some(now_mem),
        );
        ExecutionGuard {
            frame_id,
            realm_id,
            budget: self.clone(),
            realm_backstop: separate_backstop.then(|| realm_backstop.clone()),
            lua: Some(lua.clone()),
            _thread_bound: PhantomData,
        }
    }

    fn open_frame_window(&self, accumulated_us: u64) {
        self.counters
            .frame_cpu_start
            .store(thread_cpu_us(), Ordering::Release);
        self.schedule_frame_check(accumulated_us);
    }

    fn schedule_frame_check(&self, elapsed_us: u64) {
        let remaining = self.config.frame_budget_us.saturating_sub(elapsed_us);
        self.counters
            .frame_check_after
            .store(coarse_now_us().saturating_add(remaining), Ordering::Release);
    }

    fn frame_window_cpu_us(&self) -> u64 {
        thread_cpu_us().saturating_sub(self.counters.frame_cpu_start.load(Ordering::Acquire))
    }

    fn suspend_frame_clock(&self) {
        if self
            .counters
            .frame_pause_depth
            .fetch_add(1, Ordering::AcqRel)
            == 0
        {
            let deadline = self
                .counters
                .frame_check_after
                .swap(FRAME_CLOCK_PAUSED, Ordering::AcqRel);
            if deadline != FRAME_CLOCK_PAUSED {
                self.counters
                    .frame_accumulated_us
                    .fetch_add(self.frame_window_cpu_us(), Ordering::AcqRel);
            }
        }
    }

    fn resume_frame_clock(&self) {
        let previous = self
            .counters
            .frame_pause_depth
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |depth| {
                depth.checked_sub(1)
            });
        if previous == Ok(1) {
            let accumulated = self.counters.frame_accumulated_us.load(Ordering::Acquire);
            self.open_frame_window(accumulated);
        }
    }

    /// Pause the frame-time clock for the duration of a blocking host
    /// operation (for example waiting on a child process), which already has
    /// its own timeout. `frame_budget_us` bounds the script's own CPU time
    /// per callback, not time spent blocked on a host operation the sandbox
    /// separately times out.
    pub(crate) fn pause_frame_clock(&self) -> FramePause {
        self.suspend_frame_clock();
        FramePause {
            budget: self.clone(),
            _thread_bound: PhantomData,
        }
    }

    /// Charge one unit for one interpreter checkpoint.
    ///
    /// Luau fires the interrupt at loop back-edges and call/return boundaries,
    /// not once per fixed count of executed instructions, so a firing is worth
    /// exactly one unit. Charging a firing as if it stood for a thousand
    /// instructions cut the real ceiling to a thousand loop iterations per
    /// callback and killed ordinary backend startup work.
    ///
    /// The same checkpoint also enforces `frame_budget_us`: a script whose
    /// loop back-edges and calls never exhaust the instruction budget can
    /// still hold the frame far longer than one frame's CPU time, since each
    /// checkpoint may do arbitrarily expensive work between interrupts.
    /// Charge `count` interpreter checkpoints and check the time limit.
    /// Returns how many more the callback may make.
    pub(crate) fn checkpoint(&self, count: u64) -> Result<u64, ResourceLimit> {
        if self.counters.callback_depth.load(Ordering::Acquire) == 0 {
            return Ok(u64::MAX);
        }
        let previous = self.charge_instructions(count);
        if previous < count {
            return Err(ResourceLimit {
                kind: ResourceKind::Instruction,
                limit: self.config.instruction_budget,
            });
        }
        let deadline = self.counters.frame_check_after.load(Ordering::Acquire);
        if deadline != FRAME_CLOCK_PAUSED && coarse_now_us() >= deadline {
            let elapsed_us = self.counters.frame_accumulated_us.load(Ordering::Acquire)
                + self.frame_window_cpu_us();
            if elapsed_us > self.config.frame_budget_us {
                return Err(ResourceLimit {
                    kind: ResourceKind::FrameTime,
                    limit: self.config.frame_budget_us,
                });
            }
            self.schedule_frame_check(elapsed_us);
        }
        Ok(previous - count)
    }

    /// Returns the instructions that remained before the charge.
    fn charge_instructions(&self, count: u64) -> u64 {
        self.counters
            .instructions_executed
            .fetch_add(count, Ordering::Relaxed);
        self.counters
            .remaining_instructions
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |remaining| {
                Some(remaining.saturating_sub(count))
            })
            .unwrap_or(0)
    }

    pub(crate) fn reserve_output(&self, bytes: usize) -> Result<(), ResourceLimit> {
        self.reserve_aggregate(bytes as u64)?;
        if let Err(error) = reserve_counter(
            &self.counters.callback_output,
            bytes as u64,
            self.config.output_budget,
            ResourceKind::Output,
        ) {
            self.release_aggregate(bytes as u64);
            return Err(error);
        }
        Ok(())
    }

    /// Move a storage document's aggregate charge from its previous size to
    /// its next size. Storage is resident state, so a rewrite charges only
    /// growth and shrinking releases the difference.
    pub(crate) fn recharge_storage(&self, previous: u64, next: u64) -> Result<(), ResourceLimit> {
        if next > previous {
            self.reserve_aggregate(next - previous)
        } else {
            self.release_aggregate(previous - next);
            Ok(())
        }
    }

    fn reserve_aggregate(&self, amount: u64) -> Result<(), ResourceLimit> {
        reserve_counter(
            &self.counters.aggregate,
            amount,
            self.config.aggregate_resource_budget,
            ResourceKind::Aggregate,
        )
    }

    #[cfg(test)]
    pub(crate) fn aggregate_in_use(&self) -> u64 {
        self.counters.aggregate.load(Ordering::Acquire)
    }

    fn release_aggregate(&self, amount: u64) {
        self.counters.aggregate.fetch_sub(amount, Ordering::AcqRel);
    }

    pub(crate) fn reserve_queue(&self) -> Result<(), ResourceLimit> {
        self.reserve_aggregate(1)?;
        if let Err(error) = reserve_counter(
            &self.counters.queued_items,
            1,
            self.config.queue_budget,
            ResourceKind::Queue,
        ) {
            self.release_aggregate(1);
            return Err(error);
        }
        Ok(())
    }

    pub(crate) fn reserve_event(&self) -> Result<(), ResourceLimit> {
        self.reserve_aggregate(1)?;
        if let Err(error) = reserve_counter(
            &self.counters.events,
            1,
            self.config.event_budget,
            ResourceKind::Event,
        ) {
            self.release_aggregate(1);
            return Err(error);
        }
        Ok(())
    }

    pub(crate) fn release_event(&self, count: usize) {
        self.counters
            .events
            .fetch_sub(count as u64, Ordering::AcqRel);
        self.release_aggregate(count as u64);
    }

    pub(crate) fn reserve_queued_output(&self, bytes: usize) -> Result<(), ResourceLimit> {
        self.reserve_aggregate(bytes as u64)?;
        if let Err(error) = reserve_counter(
            &self.counters.queued_output,
            bytes as u64,
            self.config.output_budget,
            ResourceKind::Output,
        ) {
            self.release_aggregate(bytes as u64);
            return Err(error);
        }
        Ok(())
    }

    pub(crate) fn release_queued_output(&self, bytes: usize) {
        self.counters
            .queued_output
            .fetch_sub(bytes as u64, Ordering::AcqRel);
        self.release_aggregate(bytes as u64);
    }

    pub(crate) fn acquire_child(&self) -> Result<(), ResourceLimit> {
        self.reserve_aggregate(1)?;
        if let Err(error) = reserve_counter(
            &self.counters.active_children,
            1,
            self.config.child_process_budget,
            ResourceKind::ChildProcess,
        ) {
            self.release_aggregate(1);
            return Err(error);
        }
        Ok(())
    }

    pub(crate) fn release_child(&self) {
        self.counters.active_children.fetch_sub(1, Ordering::AcqRel);
        self.release_aggregate(1);
    }

    pub(crate) fn release_queue(&self, count: usize) {
        self.counters
            .queued_items
            .fetch_sub(count as u64, Ordering::AcqRel);
        self.release_aggregate(count as u64);
    }
}

/// RAII handle from [`ResourceBudget::pause_frame_clock`]. Resumes the frame
/// clock on drop; nested pauses only resume once the outermost handle drops.
#[derive(Debug)]
pub(crate) struct FramePause {
    budget: ResourceBudget,
    _thread_bound: PhantomData<Rc<()>>,
}

impl Drop for FramePause {
    fn drop(&mut self) {
        self.budget.resume_frame_clock();
    }
}

const FRAME_CLOCK_PAUSED: u64 = u64::MAX;

/// Monotonic microseconds from the kernel's tick-granular clock. The frame
/// budget is tens of milliseconds and is checked at every interpreter
/// checkpoint, so a vDSO read of the cached tick time (no hardware clock
/// access; resolution one tick) replaces a precise read that costs about a
/// microsecond on HPET-clocked machines.
fn coarse_now_us() -> u64 {
    clock_us(libc::CLOCK_MONOTONIC_COARSE)
}

pub(crate) fn thread_cpu_us() -> u64 {
    clock_us(libc::CLOCK_THREAD_CPUTIME_ID)
}

fn clock_us(clock: libc::clockid_t) -> u64 {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `now` is a valid, writable timespec for the duration of the call.
    unsafe { libc::clock_gettime(clock, &mut now) };
    (now.tv_sec as u64)
        .saturating_mul(1_000_000)
        .saturating_add(now.tv_nsec as u64 / 1_000)
}

fn reserve_counter(
    counter: &AtomicU64,
    amount: u64,
    limit: u64,
    kind: ResourceKind,
) -> Result<(), ResourceLimit> {
    let result = counter.fetch_update(Ordering::AcqRel, Ordering::Acquire, |current| {
        current.checked_add(amount).filter(|next| *next <= limit)
    });
    if result.is_err() {
        Err(ResourceLimit { kind, limit })
    } else {
        Ok(())
    }
}

struct ActiveBudgetFrame {
    id: u64,
    realm_id: usize,
    budget: ResourceBudget,
    realm_backstop: Option<ResourceBudget>,
    heap_cursor: Option<usize>,
    cpu_cursor: Option<u64>,
}

impl ActiveBudgetFrame {
    fn settle_cpu(&mut self) {
        if let Some(start) = self.cpu_cursor.take() {
            self.budget.counters.cpu_us.fetch_add(
                thread_cpu_us().saturating_sub(start),
                Ordering::Relaxed,
            );
        }
    }

    fn resume_cpu(&mut self) {
        if self.budget.counters.profiling.load(Ordering::Relaxed) {
            self.cpu_cursor = Some(thread_cpu_us());
        }
    }
}

/// Interpreter checkpoints between two full checks. The interpreter makes one
/// on every call and loop back-edge, and a full check costs tens of times
/// more than such a step, so scripts would mostly run the check.
const MAX_CHECKPOINT_STRIDE: u64 = 16;

/// Checkpoints on this thread that are not charged yet.
#[derive(Clone, Copy)]
struct CheckpointStride {
    size: u32,
    /// Checkpoints until the next full check, that one included.
    left: u32,
}

impl CheckpointStride {
    const CHECK_NEXT: Self = Self { size: 1, left: 1 };

    /// Never longer than the budget, so a limit is hit at its exact count.
    fn up_to(remaining: u64) -> Self {
        let size = remaining.clamp(1, MAX_CHECKPOINT_STRIDE) as u32;
        Self { size, left: size }
    }
}

/// mlua's own hook, called on every full check.
static FULL_CHECKPOINT: std::sync::OnceLock<
    unsafe extern "C-unwind" fn(*mut mlua::ffi::lua_State, std::ffi::c_int),
> = std::sync::OnceLock::new();

unsafe extern "C-unwind" fn stride_checkpoint(
    state: *mut mlua::ffi::lua_State,
    gc: std::ffi::c_int,
) {
    // Collector steps are not checkpoints.
    if gc >= 0 {
        return;
    }
    let mut stride = CHECKPOINT_STRIDE.get();
    if stride.left > 1 {
        stride.left -= 1;
        CHECKPOINT_STRIDE.set(stride);
        return;
    }
    if let Some(full) = FULL_CHECKPOINT.get() {
        // SAFETY: the interpreter's arguments are passed on unchanged.
        unsafe { full(state, gc) };
    }
}

/// Charge the checkpoints of an unfinished stride to the callback that made
/// them, before another callback starts or this one ends.
fn settle_checkpoints(stack: &[ActiveBudgetFrame]) {
    let stride = CHECKPOINT_STRIDE.replace(CheckpointStride::CHECK_NEXT);
    let made = u64::from(stride.size - stride.left);
    if made > 0
        && let Some(frame) = stack.last()
    {
        frame.budget.charge_instructions(made);
        if let Some(realm) = &frame.realm_backstop {
            realm.charge_instructions(made);
        }
    }
}

thread_local! {
    static CHECKPOINT_STRIDE: Cell<CheckpointStride> =
        const { Cell::new(CheckpointStride::CHECK_NEXT) };
    static ACTIVE_BUDGET_STACK: RefCell<Vec<ActiveBudgetFrame>> = const { RefCell::new(Vec::new()) };
    static NEXT_FRAME_ID: Cell<u64> = const { Cell::new(1) };
}

fn next_frame_id() -> u64 {
    NEXT_FRAME_ID.with(|cell| {
        let id = cell.get();
        cell.set(id.wrapping_add(1));
        id
    })
}

fn push_active_frame(
    realm_id: usize,
    budget: ResourceBudget,
    realm_backstop: Option<ResourceBudget>,
    previous_depth: u32,
    now_mem: Option<usize>,
) -> u64 {
    let id = next_frame_id();
    ACTIVE_BUDGET_STACK.with(|stack| {
        let mut stack = stack.borrow_mut();
        settle_checkpoints(&stack);
        if let Some(prev) = stack
            .iter_mut()
            .rev()
            .find(|frame| frame.realm_id == realm_id)
        {
            if let (Some(now_mem), Some(prev_mem)) = (now_mem, prev.heap_cursor) {
                prev.budget
                    .apply_heap_delta(now_mem as i64 - prev_mem as i64);
                prev.heap_cursor = Some(now_mem);
            }
            if !prev.budget.same_counters(&budget) {
                prev.budget.suspend_frame_clock();
                if previous_depth > 0 {
                    budget.resume_frame_clock();
                }
            }
        }
        // CPU time belongs only to the innermost callback, even across VMs.
        if let Some(parent) = stack.last_mut() {
            parent.settle_cpu();
        }
        let mut frame = ActiveBudgetFrame {
            id,
            realm_id,
            budget,
            realm_backstop,
            heap_cursor: now_mem,
            cpu_cursor: None,
        };
        frame.resume_cpu();
        stack.push(frame);
    });
    id
}

fn pop_active_frame(id: u64, realm_id: usize, now_mem: Option<usize>) {
    ACTIVE_BUDGET_STACK.with(|stack| {
        let mut stack = stack.borrow_mut();
        settle_checkpoints(&stack);
        let removed = if stack.last().is_some_and(|frame| frame.id == id) {
            stack.pop()
        } else {
            stack
                .iter()
                .rposition(|frame| frame.id == id)
                .map(|index| stack.remove(index))
        };
        let Some(mut frame) = removed else {
            return;
        };
        frame.settle_cpu();
        if let Some(parent) = stack.last_mut()
            && parent.cpu_cursor.is_none()
        {
            parent.resume_cpu();
        }
        if let (Some(now_mem), Some(prev_mem)) = (now_mem, frame.heap_cursor) {
            frame
                .budget
                .apply_heap_delta(now_mem as i64 - prev_mem as i64);
        }
        if let Some(prev) = stack
            .iter_mut()
            .rev()
            .find(|frame| frame.realm_id == realm_id)
        {
            if let Some(now_mem) = now_mem
                && prev.heap_cursor.is_some()
            {
                prev.heap_cursor = Some(now_mem);
            }
            if !prev.budget.same_counters(&frame.budget) {
                if frame
                    .budget
                    .counters
                    .callback_depth
                    .load(Ordering::Acquire)
                    > 1
                {
                    frame.budget.suspend_frame_clock();
                }
                prev.budget.resume_frame_clock();
            }
        }
    });
}

fn checkpoint_realm(realm_budget: &ResourceBudget, lua: &Lua) -> Result<(), ResourceLimit> {
    // A script can catch the error, so the next checkpoint has to check again.
    let made = CHECKPOINT_STRIDE.replace(CheckpointStride::CHECK_NEXT).size;
    let remaining = checkpoint_active(realm_budget, lua, u64::from(made))?;
    CHECKPOINT_STRIDE.set(CheckpointStride::up_to(remaining));
    Ok(())
}

/// Charge `made` checkpoints to the running callback and to its realm.
/// Returns how many more both allow.
fn checkpoint_active(
    realm_budget: &ResourceBudget,
    lua: &Lua,
    made: u64,
) -> Result<u64, ResourceLimit> {
    let realm_id = realm_budget.identity();
    let active = ACTIVE_BUDGET_STACK.with(|stack| -> Result<_, ResourceLimit> {
        let mut stack = stack.borrow_mut();
        let Some(top) = stack
            .iter_mut()
            .rev()
            .find(|frame| frame.realm_id == realm_id)
        else {
            return Ok(None);
        };
        let remaining = top.budget.checkpoint(made)?;
        if let Some(prev_mem) = top.heap_cursor {
            let now_mem = lua.used_memory();
            if now_mem != prev_mem {
                top.heap_cursor = Some(now_mem);
                top.budget
                    .apply_heap_delta(now_mem as i64 - prev_mem as i64);
            }
            if top.budget.check_heap_limit().is_err() {
                return Ok(Some((
                    top.budget.same_counters(realm_budget),
                    remaining,
                    Some(top.budget.clone()),
                )));
            }
        }
        Ok(Some((top.budget.same_counters(realm_budget), remaining, None)))
    })?;
    // Collecting can run host destructors, so the stack must not be borrowed.
    if let Some((_, _, Some(budget))) = &active {
        budget.check_live_heap_limit(lua)?;
    }
    match active {
        Some((true, remaining, _)) => Ok(remaining),
        Some((false, remaining, _)) => Ok(remaining.min(realm_budget.checkpoint(made)?)),
        None => realm_budget.checkpoint(made),
    }
}

/// An execution window. Nested host calls share the outer window, so one
/// callback cannot reset its own instruction or output budget by re-entering
/// the host.
#[derive(Debug)]
pub(crate) struct ExecutionGuard {
    frame_id: u64,
    realm_id: usize,
    budget: ResourceBudget,
    realm_backstop: Option<ResourceBudget>,
    lua: Option<Lua>,
    _thread_bound: PhantomData<Rc<()>>,
}

impl ExecutionGuard {
    /// Settle the callback's final heap delta and verify its soft heap ceiling.
    pub(crate) fn finish(self) -> Result<(), ResourceLimit> {
        let budget = self.budget.clone();
        let lua = self.lua.clone();
        drop(self);
        match &lua {
            Some(lua) => budget.check_live_heap_limit(lua),
            None => budget.check_heap_limit(),
        }
    }
}

impl Drop for ExecutionGuard {
    fn drop(&mut self) {
        let now_mem = self.lua.as_ref().map(Lua::used_memory);
        pop_active_frame(self.frame_id, self.realm_id, now_mem);
        self.budget.leave_callback_window();
        if let Some(backstop) = &self.realm_backstop {
            backstop.leave_callback_window();
        }
    }
}

/// Interpreter policy plus the host-resource broker for one realm.
#[derive(Debug, Clone)]
pub(crate) struct RuntimePolicy {
    budget: ResourceBudget,
    heap: Arc<RealmHeap>,
}

impl RuntimePolicy {
    pub(crate) fn new(config: SandboxConfig) -> Self {
        Self {
            budget: ResourceBudget::new(config),
            heap: Arc::default(),
        }
    }

    pub(crate) fn default() -> Self {
        Self::new(SandboxConfig::default())
    }

    /// Derive an independent per-context budget for one component sharing this
    /// realm, with a soft heap ceiling below the VM-wide `memory_limit`.
    pub(crate) fn new_context_budget(&self) -> ResourceBudget {
        let mut config = self.budget.config().clone();
        config.memory_limit = (config.memory_limit / CONTEXT_HEAP_LIMIT_DIVISOR)
            .min(MAX_CONTEXT_HEAP_LIMIT)
            .max(1);
        let mut budget = ResourceBudget::new(config);
        budget.realm_heap = Some(self.heap.clone());
        self.heap
            .contexts
            .lock()
            .unwrap()
            .push(Arc::downgrade(&budget.counters));
        budget
    }

    /// Apply every interpreter-side part of the policy exactly once when a
    /// realm is created. Host-side budgets continue to use the same broker.
    pub(crate) fn install(&self, lua: &Lua) -> mlua::Result<()> {
        // Host tables are intentionally replaceable by the runtime while a
        // module is alive (for example, when a capability is revoked). Keep
        // Luau's import optimization from caching a stale `mesh` member.
        lua.set_compiler(sandbox_compiler());
        // Contexts share one realm and are isolated only by their environment
        // tables. `getfenv` on any function another context handed over (a
        // bind:this call, a callback) would return that context's environment
        // with its `mesh` API and storage, so neither function is reachable.
        let globals = lua.globals();
        globals.raw_remove("getfenv")?;
        globals.raw_remove("setfenv")?;
        // `debug.info(level, "f")` returns the functions on the call stack,
        // which are another context's when it called this one.
        globals
            .get::<mlua::Table>("debug")?
            .raw_remove("info")?;
        install_os_date(lua)?;
        install_os_time(lua)?;
        lua.sandbox(true)?;
        lua.set_memory_limit(self.budget.config().memory_limit as usize)?;
        self.heap
            .baseline
            .store(lua.used_memory() as u64, Ordering::Release);
        let budget = self.budget.clone();
        lua.set_interrupt(move |lua| {
            checkpoint_realm(&budget, lua)
                .map(|_| VmState::Continue)
                .map_err(mlua::Error::external)
        });
        // SAFETY: only the hook pointer is exchanged, for one with the same
        // signature that forwards to it. The Lua stack is not touched.
        unsafe {
            lua.exec_raw::<()>((), |state| {
                let callbacks = mlua::ffi::lua_callbacks(state);
                if let Some(full) = (*callbacks).interrupt {
                    FULL_CHECKPOINT.get_or_init(|| full);
                    (*callbacks).interrupt = Some(stride_checkpoint);
                }
            })
        }
    }

    pub(crate) fn budget(&self) -> ResourceBudget {
        self.budget.clone()
    }

    pub(crate) fn begin_callback(&self) -> ExecutionGuard {
        self.budget.begin_callback()
    }

    pub(crate) fn storage_budget(&self) -> u64 {
        self.budget.config().storage_budget
    }
}

/// Luau's `os.date` accepts only the C89 `strftime` conversions and raises
/// on the rest. Widely used POSIX conversions are expanded here, from the
/// native `*t` table, before the native function formats what remains.
fn install_os_date(lua: &Lua) -> mlua::Result<()> {
    let os: mlua::Table = lua.globals().get("os")?;
    let native: mlua::Function = os.get("date")?;
    let date = lua.create_function(
        move |_, (format, time): (Option<mlua::String>, mlua::Value)| -> mlua::Result<mlua::Value> {
            let time = if time.is_nil() { mlua::Value::Number(wall_seconds()) } else { time };
            let Some(format) = format else {
                return native.call((mlua::Value::Nil, time));
            };
            let format = format.to_str()?.to_owned();
            if !has_extended_conversion(&format) {
                return native.call((format, time));
            }
            let (utc, body) = match format.strip_prefix('!') {
                Some(body) => (true, body),
                None => (false, format.as_str()),
            };
            let fields = match native.call::<mlua::Value>((if utc { "!*t" } else { "*t" }, time.clone()))? {
                mlua::Value::Table(table) => DateFields::from_table(&table)?,
                other => return Ok(other),
            };
            let mut rewritten = String::with_capacity(body.len() + 1);
            if utc {
                rewritten.push('!');
            }
            rewritten.push_str(&expand_extended_conversions(body, &fields));
            native.call((rewritten, time))
        },
    )?;
    os.set("date", date)
}

/// `os.time()` with no table reads [`crate::clock::wall_now`], so a held
/// test clock moves it; a table argument still goes to the native function.
fn install_os_time(lua: &Lua) -> mlua::Result<()> {
    let os: mlua::Table = lua.globals().get("os")?;
    let native: mlua::Function = os.get("time")?;
    let time = lua.create_function(move |_, table: mlua::Value| -> mlua::Result<mlua::Value> {
        if table.is_nil() {
            return Ok(mlua::Value::Number(wall_seconds()));
        }
        native.call(table)
    })?;
    os.set("time", time)
}

fn wall_seconds() -> f64 {
    crate::clock::wall_now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as f64)
        .unwrap_or_default()
}

const EXTENDED_DATE_CONVERSIONS: &str = "CDFGRTVeghklntu";

fn has_extended_conversion(format: &str) -> bool {
    let mut chars = format.chars();
    while let Some(ch) = chars.next() {
        if ch == '%' {
            match chars.next() {
                Some(next) if EXTENDED_DATE_CONVERSIONS.contains(next) => return true,
                _ => {}
            }
        }
    }
    false
}

#[derive(Debug, Clone, Copy)]
struct DateFields {
    year: i64,
    hour: i64,
    day: i64,
    /// 1 = Sunday, as in the native `*t` table.
    wday: i64,
    /// 1 = January 1st.
    yday: i64,
}

impl DateFields {
    fn from_table(table: &mlua::Table) -> mlua::Result<Self> {
        Ok(Self {
            year: table.get("year")?,
            hour: table.get("hour")?,
            day: table.get("day")?,
            wday: table.get("wday")?,
            yday: table.get("yday")?,
        })
    }

    /// ISO 8601 weekday, 1 = Monday.
    fn iso_weekday(self) -> i64 {
        (self.wday + 5) % 7 + 1
    }

    /// ISO 8601 week-numbering year and week (ISO 8601 §3.2.2).
    fn iso_week(self) -> (i64, i64) {
        let week = (self.yday - self.iso_weekday() + 10) / 7;
        if week < 1 {
            (self.year - 1, iso_weeks_in_year(self.year - 1))
        } else if week > iso_weeks_in_year(self.year) {
            (self.year + 1, 1)
        } else {
            (self.year, week)
        }
    }
}

fn iso_weeks_in_year(year: i64) -> i64 {
    let weekday_of_dec_31 = |year: i64| (year + year / 4 - year / 100 + year / 400).rem_euclid(7);
    if weekday_of_dec_31(year) == 4 || weekday_of_dec_31(year - 1) == 3 {
        53
    } else {
        52
    }
}

fn expand_extended_conversions(format: &str, fields: &DateFields) -> String {
    let mut out = String::with_capacity(format.len());
    let mut chars = format.chars();
    while let Some(ch) = chars.next() {
        if ch != '%' {
            out.push(ch);
            continue;
        }
        let Some(conversion) = chars.next() else {
            out.push('%');
            break;
        };
        let hour12 = (fields.hour + 11) % 12 + 1;
        match conversion {
            'C' => out.push_str(&format!("{:02}", fields.year.div_euclid(100))),
            'D' => out.push_str("%m/%d/%y"),
            'F' => out.push_str("%Y-%m-%d"),
            'G' => out.push_str(&fields.iso_week().0.to_string()),
            'R' => out.push_str("%H:%M"),
            'T' => out.push_str("%H:%M:%S"),
            'V' => out.push_str(&format!("{:02}", fields.iso_week().1)),
            'e' => out.push_str(&format!("{:>2}", fields.day)),
            'g' => out.push_str(&format!("{:02}", fields.iso_week().0.rem_euclid(100))),
            'h' => out.push_str("%b"),
            'k' => out.push_str(&format!("{:>2}", fields.hour)),
            'l' => out.push_str(&format!("{hour12:>2}")),
            'n' => out.push('\n'),
            't' => out.push('\t'),
            'u' => out.push_str(&fields.iso_weekday().to_string()),
            other => {
                out.push('%');
                out.push(other);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use mlua::Lua;

    #[cfg(feature = "manual-clock")]
    #[test]
    fn os_time_and_date_follow_a_held_clock() {
        let start = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_800_000_000);
        let clock = crate::clock::ManualClock::hold_at(start);
        let lua = Lua::new();
        RuntimePolicy::default().install(&lua).unwrap();
        let read = |lua: &Lua| -> (i64, String, i64) {
            lua.load("return os.time(), os.date('!%H:%M:%S'), os.time({ year = 2021, month = 1, day = 3, hour = 12 })")
                .eval()
                .unwrap()
        };
        let (now, formatted, fixed) = read(&lua);
        assert_eq!(now, 1_800_000_000);
        assert_eq!(formatted, "08:00:00");
        clock.advance(std::time::Duration::from_secs(90));
        let (later, formatted, again) = read(&lua);
        assert_eq!(later, 1_800_000_090);
        assert_eq!(formatted, "08:01:30");
        assert_eq!(again, fixed);
    }

    #[test]
    fn os_date_formats_iso_weeks_and_other_posix_conversions() {
        let lua = Lua::new();
        RuntimePolicy::default().install(&lua).unwrap();
        // 2021-01-03 is a Sunday in ISO week 53 of 2020; 2024-12-30 is a
        // Monday in week 1 of 2025.
        let formatted: (String, String, String, String) = lua
            .load(
                r#"
                local sunday = os.time({ year = 2021, month = 1, day = 3, hour = 12 })
                local monday = os.time({ year = 2024, month = 12, day = 30, hour = 7 })
                local midyear = os.time({ year = 2026, month = 12, day = 13, hour = 9 })
                return os.date("!%G-W%V-%u", sunday),
                    os.date("!%G-W%V-%u %g", monday),
                    os.date("!%F %T %e|%k|%l %%V", midyear),
                    os.date("!%V", midyear)
                "#,
            )
            .eval()
            .unwrap();
        assert_eq!(formatted.0, "2020-W53-7");
        assert_eq!(formatted.1, "2025-W01-1 25");
        assert_eq!(formatted.2, "2026-12-13 09:00:00 13| 9| 9 %V");
        assert_eq!(formatted.3, "50");
    }

    #[test]
    fn policy_removes_environment_access_from_the_realm() {
        let lua = Lua::new();
        RuntimePolicy::default().install(&lua).unwrap();
        let exposed: (bool, bool) = lua
            .load("return getfenv ~= nil, setfenv ~= nil")
            .eval()
            .unwrap();
        assert_eq!(exposed, (false, false));
    }

    #[test]
    fn policy_installs_sandbox_memory_and_instruction_limits() {
        let mut config = SandboxConfig::default();
        config.instruction_budget = 1_000;
        config.frame_budget_us = 1_000_000;
        let policy = RuntimePolicy::new(config);
        let lua = Lua::new();
        policy.install(&lua).unwrap();
        let _guard = policy.begin_callback();
        let result = lua.load("while true do end").exec();
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("instruction"));
    }

    /// Luau checkpoints per loop back-edge and call, so charging a firing as a
    /// thousand instructions left roughly a thousand iterations per callback
    /// and aborted ordinary backend startup work.
    #[test]
    fn ordinary_loops_and_calls_fit_inside_the_default_budget() {
        // Isolate the instruction budget from the frame-time budget: an
        // unoptimized debug build of the interpreter can take longer than one
        // production frame to run ten thousand iterations.
        let mut config = SandboxConfig::default();
        config.frame_budget_us = 1_000_000;
        let policy = RuntimePolicy::new(config);
        let lua = Lua::new();
        policy.install(&lua).unwrap();
        let _guard = policy.begin_callback();

        lua.load(
            "local function step(acc) return acc + 1 end
             local total = 0
             for _ = 1, 10000 do total = step(total) end
             assert(total == 10000)",
        )
        .exec()
        .expect("ten thousand iterations and calls stay inside the default budget");
    }

    #[test]
    fn the_budget_counts_one_unit_for_each_interpreter_checkpoint() {
        let mut config = SandboxConfig::default();
        config.instruction_budget = 5_000;
        config.frame_budget_us = 1_000_000;
        let policy = RuntimePolicy::new(config);
        let lua = Lua::new();
        policy.install(&lua).unwrap();
        let _guard = policy.begin_callback();

        let error = lua
            .load("local total = 0 for _ = 1, 100000 do total = total + 1 end")
            .exec()
            .expect_err("a loop past the budget still aborts");
        assert!(error.to_string().contains("instruction"));
    }

    #[test]
    fn the_instruction_limit_is_hit_at_its_exact_count() {
        let iterations = |instruction_budget| {
            let mut config = SandboxConfig::default();
            config.instruction_budget = instruction_budget;
            config.frame_budget_us = 1_000_000;
            let policy = RuntimePolicy::new(config);
            let lua = Lua::new();
            policy.install(&lua).unwrap();
            let run = lua
                .load(
                    "local n = 0
                     local ok = pcall(function() while true do n += 1 end end)
                     local again = pcall(function() while true do n += 1 end end)
                     return ok or again, n",
                )
                .into_function()
                .unwrap();
            // The outer chunk cannot make another checkpoint once the budget is
            // spent, so the counts are read after the window closed.
            let counter = lua
                .load("n = 0 return function() while true do n += 1 end end")
                .eval::<mlua::Function>()
                .unwrap();
            let guard = policy.begin_callback();
            assert!(run.call::<(bool, u64)>(()).is_err(), "the limit cannot be caught away");
            drop(guard);
            let guard = policy.begin_callback();
            assert!(counter.call::<()>(()).is_err());
            drop(guard);
            lua.globals().get::<u64>("n").unwrap()
        };
        for budget in 1_000..=1_020 {
            // The body runs once more before the refused back-edge.
            assert_eq!(iterations(budget), budget + 1);
        }
    }

    #[test]
    fn an_unfinished_stride_is_charged_to_the_context_that_ran_it() {
        let policy = RuntimePolicy::default();
        let lua = Lua::new();
        policy.install(&lua).unwrap();
        let (outer, inner) = (policy.new_context_budget(), policy.new_context_budget());
        let run = |budget: &ResourceBudget, count: u32| {
            let before = budget.instructions_executed();
            let guard = budget.begin_context_callback(&policy.budget(), &lua);
            lua.load("for _ = 1, ... do end").call::<()>(count).unwrap();
            drop(guard);
            budget.instructions_executed() - before
        };
        let base = run(&outer, 100);
        assert_eq!(run(&outer, 103), base + 3);
        assert_eq!(run(&outer, 117), base + 17);

        // A nested callback of another context interrupts the outer stride.
        let before = (outer.instructions_executed(), inner.instructions_executed());
        let guard = outer.begin_context_callback(&policy.budget(), &lua);
        lua.load("for _ = 1, 100 do end").exec().unwrap();
        let nested = run(&inner, 200);
        lua.load("for _ = 1, 100 do end").exec().unwrap();
        drop(guard);
        assert_eq!(nested, base + 100);
        assert_eq!(inner.instructions_executed() - before.1, nested);
        assert_eq!(outer.instructions_executed() - before.0, base * 2);
        assert_eq!(
            policy.budget().instructions_executed(),
            outer.instructions_executed() + inner.instructions_executed()
        );
    }

    #[test]
    #[ignore = "release-only interpreter checkpoint cost"]
    fn interpreter_checkpoint_profile() {
        assert!(!cfg!(debug_assertions), "run with --release");
        let mut config = SandboxConfig::default();
        config.instruction_budget = u64::MAX;
        config.frame_budget_us = 60_000_000;
        let policy = RuntimePolicy::new(config);
        let lua = Lua::new();
        policy.install(&lua).unwrap();
        let context = policy.new_context_budget();
        for (name, source) in [
            ("empty loop", "for _ = 1, 2000000 do end"),
            (
                "calls",
                "local function step(n) return n + 1 end
                 local n = 0 for _ = 1, 1000000 do n = step(n) end",
            ),
            (
                "table scan",
                "local t = {} for i = 1, 1000 do t[i] = {id = i} end
                 local n = 0 for _ = 1, 1000 do for _, v in t do n += v.id end end",
            ),
            (
                "gmatch",
                "local text = string.rep('name=value;', 20000)
                 local n = 0 for k, v in string.gmatch(text, '(%w+)=(%w+)') do n += #k + #v end",
            ),
        ] {
            let function = lua.load(source).into_function().unwrap();
            let mut samples = Vec::new();
            for _ in 0..7 {
                let guard = context.begin_context_callback(&policy.budget(), &lua);
                let start = std::time::Instant::now();
                function.call::<()>(()).unwrap();
                samples.push(start.elapsed().as_secs_f64() * 1e3);
                drop(guard);
            }
            samples.sort_by(f64::total_cmp);
            eprintln!(
                "{name}: median {:.2} ms, range {:.2}-{:.2} ms",
                samples[3], samples[0], samples[6]
            );
        }
    }

    #[test]
    fn descheduled_callback_keeps_its_cpu_budget() {
        let mut config = SandboxConfig::default();
        config.frame_budget_us = 10_000;
        let policy = RuntimePolicy::new(config);
        let lua = Lua::new();
        policy.install(&lua).unwrap();
        let callback = lua
            .load("local n = 0 for i = 1, 42 do n += 1 end return n")
            .into_function()
            .unwrap();
        let _guard = policy.begin_callback();
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(callback.call::<u32>(()).unwrap(), 42);
    }

    #[test]
    fn frame_budget_aborts_a_long_running_callback_before_the_instruction_budget() {
        let mut config = SandboxConfig::default();
        config.instruction_budget = u64::MAX;
        config.frame_budget_us = 1_000;
        let policy = RuntimePolicy::new(config);
        let lua = Lua::new();
        policy.install(&lua).unwrap();
        let _guard = policy.begin_callback();

        let error = lua
            .load("while true do end")
            .exec()
            .expect_err("a callback that overruns the frame budget still aborts");
        assert!(error.to_string().contains("frame-time"));
    }

    #[test]
    fn resource_budget_rejects_output_queue_and_children() {
        let mut config = SandboxConfig::default();
        config.output_budget = 3;
        config.queue_budget = 1;
        config.child_process_budget = 1;
        let budget = ResourceBudget::new(config);
        let _guard = budget.begin_callback();
        assert!(budget.reserve_output(3).is_ok());
        assert!(budget.reserve_output(1).is_err());
        assert!(budget.reserve_queue().is_ok());
        assert!(budget.reserve_queue().is_err());
        budget.release_queue(1);
        assert!(budget.acquire_child().is_ok());
        assert!(budget.acquire_child().is_err());
        budget.release_child();
    }

    #[test]
    fn resource_budget_enforces_event_and_aggregate_limits() {
        let mut config = SandboxConfig::default();
        config.event_budget = 1;
        config.aggregate_resource_budget = 4;
        let budget = ResourceBudget::new(config);
        let _guard = budget.begin_callback();

        assert!(budget.reserve_event().is_ok());
        assert!(budget.reserve_event().is_err());
        budget.release_event(1);

        assert!(budget.reserve_output(4).is_ok());
        assert!(budget.recharge_storage(0, 1).is_err());
    }

    #[test]
    fn rewriting_storage_charges_only_its_growth() {
        let mut config = SandboxConfig::default();
        config.aggregate_resource_budget = 100;
        let budget = ResourceBudget::new(config);

        assert!(budget.recharge_storage(0, 60).is_ok());
        for _ in 0..1_000 {
            assert!(budget.recharge_storage(60, 60).is_ok());
        }
        assert!(budget.recharge_storage(60, 20).is_ok());
        assert!(budget.recharge_storage(20, 100).is_ok());
        assert!(budget.recharge_storage(100, 101).is_err());
    }

    #[test]
    fn profiling_attributes_only_active_callbacks_and_resets_each_session() {
        let realm = RuntimePolicy::default();
        let outer = realm.new_context_budget();
        let inner = realm.new_context_budget();
        assert_eq!(outer.snapshot().cpu_us, None);
        outer.set_profiling(true);
        inner.set_profiling(true);
        let a = outer.begin_callback();
        let b = inner.begin_callback();
        let paused = outer.snapshot().cpu_us;
        let start = thread_cpu_us();
        while thread_cpu_us().saturating_sub(start) < 1000 {
            std::hint::spin_loop();
        }
        drop(b);
        assert!(inner.snapshot().cpu_us.unwrap() >= 1000);
        assert_eq!(outer.snapshot().cpu_us, paused);
        drop(a);
        inner.set_profiling(false);
        assert_eq!(inner.snapshot().cpu_us, None);
        inner.set_profiling(true);
        assert_eq!(inner.snapshot().cpu_us, Some(0));
    }

    #[test]
    fn attributed_heap_clamps_at_zero_on_gc_drops() {
        let budget = ResourceBudget::new(SandboxConfig::default());
        budget.apply_heap_delta(4096);
        assert_eq!(budget.attributed_heap_bytes(), 4096);
        budget.apply_heap_delta(-1024);
        assert_eq!(budget.attributed_heap_bytes(), 3072);
        budget.apply_heap_delta(-100_000);
        assert_eq!(budget.attributed_heap_bytes(), 0);
    }

    #[test]
    fn nested_context_callbacks_attribute_instructions_and_heap_to_active_context() {
        let realm_policy = RuntimePolicy::default();
        let realm_budget = realm_policy.budget();
        let lua = Lua::new();
        realm_policy.install(&lua).unwrap();

        let budget_a = realm_policy.new_context_budget();
        let budget_b = realm_policy.new_context_budget();

        let run_a_inner = {
            let budget_a = budget_a.clone();
            let realm_budget = realm_budget.clone();
            lua.create_function(move |lua, ()| {
                let guard = budget_a.begin_context_callback(&realm_budget, lua);
                let inner: mlua::Function = lua.load(
                    "local s = 0; for i = 1, 50 do s += i end; return string.rep('a', 16384)",
                ).into_function()?;
                let _ = inner.call::<mlua::String>(())?;
                guard
                    .finish()
                    .map_err(|limit| mlua::Error::RuntimeError(limit.to_string()))
            })
            .unwrap()
        };

        let run_b = {
            let budget_b = budget_b.clone();
            let realm_budget = realm_budget.clone();
            lua.create_function(move |lua, ()| {
                let guard = budget_b.begin_context_callback(&realm_budget, lua);
                let work: mlua::Function = lua
                    .load(
                        "local cb = ...
                         local keep = {}
                         for i = 1, 2000 do
                             keep[i] = i
                         end
                         cb()
                         for i = 1, 2000 do
                             keep[i] = i + 1
                         end
                         return keep",
                    )
                    .into_function()?;
                let _ = work.call::<mlua::Table>(run_a_inner.clone())?;
                guard
                    .finish()
                    .map_err(|limit| mlua::Error::RuntimeError(limit.to_string()))
            })
            .unwrap()
        };

        {
            let guard = budget_a.begin_context_callback(&realm_budget, &lua);
            let outer: mlua::Function = lua
                .load(
                    "local call_b = ...
                     local s = 0
                     for i = 1, 50 do s += i end
                     call_b()
                     for i = 1, 50 do s += i end",
                )
                .into_function()
                .unwrap();
            outer.call::<()>(run_b).unwrap();
            guard.finish().unwrap();
        }

        assert!(
            budget_b.instructions_executed() >= 4_000,
            "B should be charged for its own ~4000 loop iterations: {}",
            budget_b.instructions_executed()
        );
        assert!(
            budget_a.instructions_executed() >= 150 && budget_a.instructions_executed() < 500,
            "A should only be charged for its outer+inner work, not B's: {}",
            budget_a.instructions_executed()
        );
        assert!(
            realm_budget.instructions_executed()
                >= budget_a.instructions_executed() + budget_b.instructions_executed(),
            "realm backstop should track the combined execution"
        );
    }

    #[test]
    fn per_context_soft_heap_ceiling_isolates_leaking_context_from_sibling() {
        let realm_policy = RuntimePolicy::default();
        let realm_budget = realm_policy.budget();
        let lua = Lua::new();
        realm_policy.install(&lua).unwrap();

        let mut config_a = SandboxConfig::default();
        config_a.memory_limit = 64 * 1024;
        let budget_a = ResourceBudget::new(config_a);
        let budget_b = realm_policy.new_context_budget();

        let bloat_error = {
            let _guard = budget_a.begin_context_callback(&realm_budget, &lua);
            lua.load(
                "local t = {}
                 for i = 1, 2000 do
                     t[i] = string.rep('x' .. i, 1024)
                 end",
            )
            .exec()
            .expect_err("context A must trip its per-context soft heap ceiling")
        };
        assert!(
            bloat_error.to_string().contains("memory"),
            "expected memory budget error, got: {bloat_error}"
        );
        assert!(budget_a.attributed_heap_bytes() > 64 * 1024);

        let result: u32 = {
            let guard = budget_b.begin_context_callback(&realm_budget, &lua);
            let value = lua
                .load("local n = 0; for i = 1, 100 do n += i end; return n")
                .eval()
                .expect("context B must keep running on the shared VM");
            guard.finish().unwrap();
            value
        };
        assert_eq!(result, 5050);
    }
}

/// The compiler options every realm loads source with. Host tables are
/// intentionally replaceable by the runtime while a module is alive (for
/// example, when a capability is revoked), so Luau's import optimization must
/// not cache a stale `mesh` member.
pub(crate) fn sandbox_compiler() -> Compiler {
    Compiler::new().add_mutable_global("mesh")
}

/// A chunk for a constant host-side Luau source, loaded from bytecode that is
/// compiled once per process instead of on every load.
pub(crate) fn load_cached<'a>(lua: &mlua::Lua, source: &'a str) -> mlua::Chunk<'a> {
    match cached_bytecode(source) {
        Some(bytecode) => lua
            .load(bytecode.to_vec())
            .set_mode(mlua::ChunkMode::Binary),
        None => lua.load(source),
    }
}

/// Bytecode for component and library sources compiled with
/// [`sandbox_compiler`]. Both load each time an instance mounts (a Settings
/// page every time it opens), so equal sources share one compilation.
/// `None` when the source does not compile; loading it as text then reports
/// the error with the chunk's name.
pub(crate) fn cached_bytecode(source: &str) -> Option<std::sync::Arc<[u8]>> {
    use std::collections::HashMap;
    use std::hash::{Hash, Hasher};
    use std::sync::{Arc, Mutex, OnceLock};
    /// Far above the shipped scripts, so visiting every shell never clears it.
    const MAX_ENTRIES: usize = 4096;
    static CACHE: OnceLock<Mutex<HashMap<u64, (Arc<str>, Arc<[u8]>)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    source.hash(&mut hasher);
    let key = hasher.finish();
    if let Some((cached, bytecode)) = cache.lock().ok()?.get(&key)
        && **cached == *source
    {
        return Some(Arc::clone(bytecode));
    }
    let bytecode: Arc<[u8]> = sandbox_compiler().compile(source).ok()?.into();
    let mut cache = cache.lock().ok()?;
    if cache.len() >= MAX_ENTRIES {
        cache.clear();
    }
    cache.insert(key, (Arc::from(source), Arc::clone(&bytecode)));
    Some(bytecode)
}

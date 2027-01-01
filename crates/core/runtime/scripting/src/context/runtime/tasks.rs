//! The per-instance task scheduler behind the `task` library.
//!
//! Each `ScriptContext` owns one deadline queue. Entries hold registry
//! references to a Luau function (`task.delay`, `task.every`) or a suspended
//! coroutine (`task.spawn` + `task.sleep`), so a pending task never crosses into the
//! shell: the shell only asks for the earliest deadline and, once it passes,
//! calls [`ScriptContext::run_due_tasks`]. Cancelling is a local queue removal.
//! A task that awaits a service call (`ticket:await()`) is parked by call id
//! instead of by deadline and becomes due when
//! [`ScriptContext::complete_service_call`] delivers the result.
//! Tasks belong to the context and are dropped with it on unmount or reload.

use super::super::ScriptError;
use super::super::lookup::{lua_err, map_lua_error};
use super::*;
use mlua::{Function, MultiValue, RegistryKey, Table, Thread, ThreadStatus, Value as LuaValue};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Pending tasks one instance may hold. A component needs a handful; the cap
/// bounds what a runaway loop can queue.
pub(crate) const MAX_PENDING_TASKS: usize = 256;

static SCHEDULE_REVISION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A counter that changes whenever any task queue's scheduled deadlines
/// change, or a queue is dropped. A caller that stored the earliest deadline
/// across several contexts can keep it while this value is unchanged.
pub fn task_schedule_revision() -> u64 {
    SCHEDULE_REVISION.load(std::sync::atomic::Ordering::Acquire)
}

pub(super) fn schedule_changed() {
    SCHEDULE_REVISION.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
}

/// The longest delay `task.delay` and `task.sleep` accept, in milliseconds.
pub(crate) const MAX_TASK_DELAY_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;

/// The shortest `task.every` interval, matching the JavaScript `mesh.every`.
pub(crate) const MIN_EVERY_INTERVAL_MS: f64 = 16.0;

pub(crate) enum TaskBody {
    Call(RegistryKey),
    Resume(RegistryKey),
    /// A `task.every` callback, re-queued under the same id before each run.
    Every(Repeating),
}

pub(crate) struct Repeating {
    callback: RegistryKey,
    interval: Duration,
    align: Option<Alignment>,
    /// The deadline this run was queued for.
    due: Instant,
}

/// A wall-clock boundary a repeating task wakes on.
#[derive(Clone, Copy)]
pub(crate) struct Alignment {
    unit_ms: u64,
    /// The boundary, in milliseconds since the Unix epoch, this run was queued for.
    boundary_ms: u64,
}

fn wall_ms(wall: std::time::SystemTime) -> u64 {
    wall.duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

impl Repeating {
    /// Queue the next run after one that started at `now`. An unaligned task
    /// keeps its fixed rate; one that fell a whole interval behind resumes one
    /// interval from now instead of running the missed beats back to back. An
    /// aligned task wakes on the first boundary at least one rounded-up
    /// interval after the previous boundary, or on the next boundary when the
    /// wall clock jumped past or before it.
    fn advance(&mut self, now: Instant) {
        match &mut self.align {
            None => {
                let next = self.due + self.interval;
                self.due = if next > now { next } else { now + self.interval };
            }
            Some(align) => {
                let wall = wall_ms(crate::clock::wall_now());
                let unit = align.unit_ms;
                let step = (self.interval.as_millis() as u64).div_ceil(unit).max(1) * unit;
                let mut next = align.boundary_ms + step;
                if next <= wall || next > wall + step + unit {
                    next = next_boundary(wall, unit);
                }
                align.boundary_ms = next;
                self.due = now + Duration::from_millis(next - wall);
            }
        }
    }
}

/// The first multiple of `unit` strictly after `wall`.
fn next_boundary(wall: u64, unit: u64) -> u64 {
    (wall / unit + 1) * unit
}

#[derive(Default)]
pub(crate) struct TaskQueue {
    next_id: u64,
    by_deadline: BTreeMap<(Instant, u64), TaskBody>,
    deadlines: HashMap<u64, Instant>,
    /// Coroutines waiting on a service call, keyed by call id.
    awaiting: HashMap<u64, (u64, RegistryKey)>,
    /// Task id to the call id it awaits, so a handle can cancel it.
    awaiting_calls: HashMap<u64, u64>,
}

impl std::fmt::Debug for TaskQueue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TaskQueue")
            .field("pending", &self.deadlines.len())
            .field("next_deadline", &self.next_deadline())
            .finish()
    }
}

impl Drop for TaskQueue {
    fn drop(&mut self) {
        if !self.by_deadline.is_empty() {
            schedule_changed();
        }
    }
}

impl TaskQueue {
    fn ensure_capacity(&self) -> mlua::Result<()> {
        if self.len() >= MAX_PENDING_TASKS {
            return Err(mlua::Error::external(format!(
                "too many pending tasks (limit {MAX_PENDING_TASKS})"
            )));
        }
        Ok(())
    }

    fn allocate_id(&mut self) -> mlua::Result<u64> {
        self.ensure_capacity()?;
        self.next_id += 1;
        Ok(self.next_id)
    }

    fn insert(&mut self, deadline: Instant, body: TaskBody) -> mlua::Result<u64> {
        let id = self.allocate_id()?;
        schedule_changed();
        self.by_deadline.insert((deadline, id), body);
        self.deadlines.insert(id, deadline);
        Ok(id)
    }

    /// Park a coroutine until `call_id` completes. A call has one awaiter; a
    /// second task awaiting the same call is an error rather than a lost wakeup.
    fn park(&mut self, id: Option<u64>, call_id: u64, thread: RegistryKey) -> mlua::Result<u64> {
        if self.awaiting.contains_key(&call_id) {
            return Err(mlua::Error::external(format!(
                "service call {call_id} is already awaited by another task"
            )));
        }
        let id = match id {
            Some(id) => {
                self.ensure_capacity()?;
                id
            }
            None => self.allocate_id()?,
        };
        self.awaiting.insert(call_id, (id, thread));
        self.awaiting_calls.insert(id, call_id);
        Ok(id)
    }

    /// Make the task awaiting `call_id`, if any, due now.
    pub(crate) fn wake(&mut self, call_id: u64) {
        self.wake_at(call_id, crate::clock::now());
    }

    pub(crate) fn wake_at(&mut self, call_id: u64, deadline: Instant) {
        if let Some((id, thread)) = self.awaiting.remove(&call_id) {
            self.awaiting_calls.remove(&id);
            self.reinsert(id, deadline, TaskBody::Resume(thread));
        }
    }

    fn reinsert(&mut self, id: u64, deadline: Instant, body: TaskBody) {
        schedule_changed();
        self.by_deadline.insert((deadline, id), body);
        self.deadlines.insert(id, deadline);
    }

    pub(crate) fn cancel(&mut self, id: u64) -> bool {
        if let Some(call_id) = self.awaiting_calls.remove(&id) {
            self.awaiting.remove(&call_id);
            return true;
        }
        let Some(deadline) = self.deadlines.remove(&id) else {
            return false;
        };
        schedule_changed();
        self.by_deadline.remove(&(deadline, id));
        true
    }

    pub(crate) fn next_deadline(&self) -> Option<Instant> {
        self.by_deadline
            .keys()
            .next()
            .map(|(deadline, _)| *deadline)
    }

    /// Requeue a repeating task under its id, unless it was cancelled while
    /// it ran.
    fn requeue(&mut self, id: u64, repeating: Repeating) {
        self.reinsert(id, repeating.due, TaskBody::Every(repeating));
    }

    // Snapshot keys only. Earlier callbacks may cancel later ones, and a
    // fresh zero-delay wakeup belongs to the next dispatch even on a frozen clock.
    pub(crate) fn due(&self, now: Instant) -> Vec<(Instant, u64)> {
        self.by_deadline
            .range(..=(now, u64::MAX))
            .map(|(key, _)| *key)
            .collect()
    }

    pub(crate) fn take_due(&mut self, key: (Instant, u64)) -> Option<TaskBody> {
        let body = self.by_deadline.remove(&key)?;
        schedule_changed();
        self.deadlines.remove(&key.1);
        Some(body)
    }

    pub(crate) fn clear(&mut self) {
        if !self.by_deadline.is_empty() {
            schedule_changed();
        }
        self.by_deadline.clear();
        self.deadlines.clear();
        self.awaiting.clear();
        self.awaiting_calls.clear();
    }

    pub(crate) fn contains(&self, id: u64) -> bool {
        self.deadlines.contains_key(&id) || self.awaiting_calls.contains_key(&id)
    }

    pub(crate) fn len(&self) -> usize {
        self.deadlines.len() + self.awaiting.len()
    }
}

pub(crate) type SharedTaskQueue = Arc<Mutex<TaskQueue>>;

fn delay_ms(value: LuaValue, what: &str) -> mlua::Result<Duration> {
    let ms = match value {
        LuaValue::Integer(value) => value as f64,
        LuaValue::Number(value) => value,
        LuaValue::Nil => 0.0,
        _ => {
            return Err(mlua::Error::external(format!(
                "{what} expects a delay in milliseconds"
            )));
        }
    };
    if !ms.is_finite() || ms < 0.0 {
        return Err(mlua::Error::external(format!(
            "{what} delay must be a finite, non-negative number of milliseconds"
        )));
    }
    if ms > MAX_TASK_DELAY_MS {
        return Err(mlua::Error::external(format!(
            "{what} delay must not exceed {MAX_TASK_DELAY_MS} ms"
        )));
    }
    Ok(Duration::from_secs_f64(ms / 1000.0))
}

/// The values a coroutine yields to ask the scheduler to resume it later:
/// after a delay, or once a service call completes. Private to the realm, so
/// no script can forge either request.
const SLEEP_TOKEN_KEY: &str = "__mesh_task_sleep";
const AWAIT_TOKEN_KEY: &str = "__mesh_task_await";

struct TaskLease {
    id: u64,
    queue: SharedTaskQueue,
    cancelled: std::sync::atomic::AtomicBool,
}

impl mlua::UserData for TaskLease {}

impl TaskLease {
    fn cancel(&self) -> bool {
        if self.queue.lock().unwrap().cancel(self.id) {
            self.cancelled.store(true, std::sync::atomic::Ordering::Release);
            return true;
        }
        false
    }
}

fn task_handle(lua: &mlua::Lua, queue: &SharedTaskQueue, id: u64) -> mlua::Result<Table> {
    let handle = lua.create_table()?;
    handle.raw_set("id", id)?;
    let lease = lua.create_userdata(TaskLease {
        id,
        queue: Arc::clone(queue),
        cancelled: false.into(),
    })?;
    handle.raw_set("__mesh_task", lease.clone())?;
    let pending = lease.clone();
    handle.raw_set(
        "pending",
        lua.create_function(move |_, ()| {
            let lease = pending.borrow::<TaskLease>()?;
            Ok(lease.queue.lock().unwrap().contains(lease.id))
        })?,
    )?;
    let cancelled = lease.clone();
    handle.raw_set(
        "cancelled",
        lua.create_function(move |_, ()| {
            Ok(cancelled.borrow::<TaskLease>()?.cancelled.load(std::sync::atomic::Ordering::Acquire))
        })?,
    )?;
    handle.raw_set(
        "cancel",
        lua.create_function(move |_, ()| Ok(lease.borrow::<TaskLease>()?.cancel()))?,
    )?;
    Ok(handle)
}

/// Where [`drive`] left a coroutine.
pub(crate) enum Driven {
    /// It returned these values.
    Finished(MultiValue),
    /// It is queued or parked under this task id.
    Suspended(u64),
}

/// Run `thread` until it finishes or yields. A `task.sleep` yield is queued
/// for resumption under `id` (or a new id) and a `ticket:await()` yield is
/// parked on its call; any other yield ends the task with an error.
pub(crate) fn drive(
    lua: &mlua::Lua,
    queue: &SharedTaskQueue,
    thread: Thread,
    args: MultiValue,
    id: Option<u64>,
) -> mlua::Result<Driven> {
    let yielded = thread.resume::<MultiValue>(args)?;
    if thread.status() != ThreadStatus::Resumable {
        return Ok(Driven::Finished(yielded));
    }
    let mut values = yielded.into_iter();
    let first = values.next().unwrap_or(LuaValue::Nil);
    let is_token = |key: &str| -> mlua::Result<bool> {
        let token: LuaValue = lua.named_registry_value(key)?;
        Ok(!token.is_nil() && first.to_pointer() == token.to_pointer())
    };
    if is_token(AWAIT_TOKEN_KEY)? {
        let call_id = match values.next() {
            Some(LuaValue::UserData(call)) => call.borrow::<AwaitedCall>()?.call_id(),
            _ => return Err(mlua::Error::external("ticket:await() lost its call id")),
        };
        let key = lua.create_registry_value(thread)?;
        return queue
            .lock()
            .unwrap()
            .park(id, call_id, key)
            .map(Driven::Suspended);
    }
    if !is_token(SLEEP_TOKEN_KEY)? {
        return Err(mlua::Error::external(
            "a task may only yield through task.sleep or ticket:await()",
        ));
    }
    let wait = delay_ms(values.next().unwrap_or(LuaValue::Nil), "task.sleep")?;
    let key = lua.create_registry_value(thread)?;
    let mut queue = queue.lock().unwrap();
    let deadline = crate::clock::now() + wait;
    match id {
        Some(id) => {
            queue.ensure_capacity()?;
            queue.reinsert(id, deadline, TaskBody::Resume(key));
            Ok(Driven::Suspended(id))
        }
        None => queue
            .insert(deadline, TaskBody::Resume(key))
            .map(Driven::Suspended),
    }
}

const SLEEP_FUNCTION_KEY: &str = "__mesh_task_sleep_fn";

/// `task.sleep`, compiled once per realm. It has to be Luau because only Luau
/// code can yield; sharing it keeps every context from compiling its own copy.
fn realm_sleep_function(lua: &mlua::Lua) -> mlua::Result<Function> {
    if let Some(sleep) = lua.named_registry_value::<Option<Function>>(SLEEP_FUNCTION_KEY)? {
        return Ok(sleep);
    }
    let token = lua.create_table()?;
    lua.set_named_registry_value(SLEEP_TOKEN_KEY, &token)?;
    let sleep = lua
        .load(
            r#"
            local token = ...
            return function(ms)
                if not coroutine.isyieldable() then
                    error("task.sleep must run inside task.spawn", 2)
                end
                coroutine.yield(token, ms)
            end
            "#,
        )
        .set_name("=task.sleep")
        .call::<Function>(token)?;
    lua.set_named_registry_value(SLEEP_FUNCTION_KEY, &sleep)?;
    Ok(sleep)
}

const AWAIT_FUNCTION_KEY: &str = "__mesh_task_await_fn";

/// A ticket's call id, carried opaquely through the `await` yield. Frontend
/// call ids start at 2^63, beyond what a Luau number holds exactly.
///
/// It is stored on the ticket, so it also owns the ticket's result: when the
/// ticket is collected, the result is released from the context's store.
pub(crate) struct AwaitedCall {
    call_id: u64,
    completions: std::sync::Weak<std::sync::Mutex<crate::context::ServiceCallCompletions>>,
}

impl AwaitedCall {
    pub(crate) fn leased(
        call_id: u64,
        completions: &crate::context::SharedServiceCallCompletions,
    ) -> Self {
        Self {
            call_id,
            completions: std::sync::Arc::downgrade(completions),
        }
    }

    /// A call whose result is not kept in a context's completion store.
    pub(crate) fn unleased(call_id: u64) -> Self {
        Self {
            call_id,
            completions: std::sync::Weak::new(),
        }
    }

    pub(crate) fn call_id(&self) -> u64 {
        self.call_id
    }
}

impl Drop for AwaitedCall {
    fn drop(&mut self) {
        // Collection can run inside any Lua allocation; never block on a lock
        // this thread might already hold. A skipped release only keeps one
        // result until the context reloads.
        if let Some(completions) = self.completions.upgrade()
            && let Ok(mut completions) = completions.try_lock()
        {
            completions.release(self.call_id);
        }
    }
}

impl mlua::UserData for AwaitedCall {}

/// The `await` of a service call ticket, compiled once per realm and bound to
/// each ticket. Inside `task.spawn` it suspends the task until the call
/// completes; elsewhere (a handler cannot yield) it returns the current
/// snapshot without blocking, as `poll` does.
pub(crate) fn realm_await_function(lua: &mlua::Lua) -> mlua::Result<Function> {
    if let Some(await_fn) = lua.named_registry_value::<Option<Function>>(AWAIT_FUNCTION_KEY)? {
        return Ok(await_fn);
    }
    let token = lua.create_table()?;
    lua.set_named_registry_value(AWAIT_TOKEN_KEY, &token)?;
    let await_fn = lua
        .load(
            r#"
            local token = ...
            return function(ticket)
                local snapshot = ticket.poll()
                if snapshot.done or not coroutine.isyieldable() then
                    return snapshot
                end
                repeat
                    coroutine.yield(token, ticket.__mesh_awaited_call)
                    snapshot = ticket.poll()
                until snapshot.done
                return snapshot
            end
            "#,
        )
        .set_name("=ticket.await")
        .call::<Function>(token)?;
    lua.set_named_registry_value(AWAIT_FUNCTION_KEY, &await_fn)?;
    Ok(await_fn)
}

pub(crate) fn create_task_library(
    lua: &mlua::Lua,
    shared_queue: &SharedTaskQueue,
) -> mlua::Result<Table> {
    let sleep = realm_sleep_function(lua)?;
    let task = lua.create_table()?;
    task.set(
        "now",
        lua.create_function(|_, ()| {
            Ok(crate::clock::wall_now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs_f64())
        })?,
    )?;

    let queue = Arc::clone(shared_queue);
    task.set(
        "delay",
        lua.create_function(move |lua, (ms, callback): (LuaValue, Function)| {
            let wait = delay_ms(ms, "task.delay")?;
            let key = lua.create_registry_value(callback)?;
            let id = queue
                .lock()
                .unwrap()
                .insert(crate::clock::now() + wait, TaskBody::Call(key))?;
            task_handle(lua, &queue, id)
        })?,
    )?;

    let queue = Arc::clone(shared_queue);
    task.set(
        "spawn",
        lua.create_function(move |lua, (callback, args): (Function, MultiValue)| {
            let thread = lua.create_thread(callback)?;
            match drive(lua, &queue, thread, args, None)? {
                Driven::Suspended(id) => task_handle(lua, &queue, id).map(LuaValue::Table),
                Driven::Finished(_) => Ok(LuaValue::Nil),
            }
        })?,
    )?;

    task.set("sleep", sleep)?;

    let queue = Arc::clone(shared_queue);
    task.set(
        "cancel",
        lua.create_function(move |_lua, handle: LuaValue| {
            let lease = match handle {
                LuaValue::Table(handle) => handle.raw_get::<LuaValue>("__mesh_task")?,
                LuaValue::Nil => return Ok(false),
                _ => return Err(mlua::Error::external("task.cancel expects a task handle")),
            };
            let LuaValue::UserData(lease) = lease else {
                return Ok(false);
            };
            let Ok(lease) = lease.borrow::<TaskLease>() else {
                return Ok(false);
            };
            Ok(Arc::ptr_eq(&lease.queue, &queue) && lease.cancel())
        })?,
    )?;

    Ok(task)
}

pub(crate) fn install_job(lua: &mlua::Lua, task: &Table) -> mlua::Result<()> {
    let job = crate::policy::load_cached(lua, include_str!("job.luau"))
        .set_name("=task.job")
        .call::<Function>(task.get::<Function>("delay")?)?;
    task.set("job", job)
}

fn every_options(options: Option<Table>) -> mlua::Result<Option<u64>> {
    let Some(options) = options else {
        return Ok(None);
    };
    match options.get::<Option<String>>("align")?.as_deref() {
        None => Ok(None),
        Some("second") => Ok(Some(1_000)),
        Some("minute") => Ok(Some(60_000)),
        Some(other) => Err(mlua::Error::external(format!(
            "task.every align must be \"second\" or \"minute\", not {other:?}"
        ))),
    }
}

/// `task.every(ms, fn, { align = "second" | "minute" }?)`, for frontend
/// scripts only: backend providers repeat work through `poll`.
fn install_every(lua: &mlua::Lua, task: &Table, shared_queue: &SharedTaskQueue) -> mlua::Result<()> {
    let queue = Arc::clone(shared_queue);
    task.set(
        "every",
        lua.create_function(
            move |lua, (ms, callback, options): (LuaValue, Function, Option<Table>)| {
                let interval = delay_ms(ms, "task.every")?;
                if interval.as_secs_f64() * 1000.0 < MIN_EVERY_INTERVAL_MS {
                    return Err(mlua::Error::external(format!(
                        "task.every needs an interval of at least {MIN_EVERY_INTERVAL_MS} ms"
                    )));
                }
                let now = crate::clock::now();
                let (align, due) = match every_options(options)? {
                    Some(unit_ms) => {
                        let wall = wall_ms(crate::clock::wall_now());
                        let boundary_ms = next_boundary(wall, unit_ms);
                        let due = now + Duration::from_millis(boundary_ms - wall);
                        (Some(Alignment { unit_ms, boundary_ms }), due)
                    }
                    None => (None, now + interval),
                };
                let repeating = Repeating {
                    callback: lua.create_registry_value(callback)?,
                    interval,
                    align,
                    due,
                };
                let id = queue
                    .lock()
                    .unwrap()
                    .insert(due, TaskBody::Every(repeating))?;
                task_handle(lua, &queue, id)
            },
        )?,
    )
}

impl ScriptContext {
    pub(super) fn install_task_api(&mut self, globals: &Table) -> Result<(), ScriptError> {
        let lua = self.lua().clone();
        let task = create_task_library(&lua, &self.tasks).map_err(lua_err)?;
        install_every(&lua, &task, &self.tasks).map_err(lua_err)?;
        install_job(&lua, &task).map_err(lua_err)?;
        globals.set("task", task).map_err(lua_err)
    }

    /// The earliest deadline among this instance's pending tasks or reactive
    /// clock readers.
    pub fn next_task_deadline(&self) -> Option<Instant> {
        match (
            self.tasks.lock().unwrap().next_deadline(),
            self.next_clock_deadline(),
        ) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    fn next_clock_deadline(&self) -> Option<Instant> {
        let computed = self
            .computeds
            .as_deref()
            .and_then(super::computed::Computeds::next_clock_boundary_ms);
        let effect = self.effect_clock_boundary_ms();
        let boundary_ms = match (computed, effect) {
            (Some(a), Some(b)) => a.min(b),
            (a, b) => a.or(b)?,
        };
        let wall = wall_ms(crate::clock::wall_now());
        Some(crate::clock::now() + Duration::from_millis(boundary_ms.saturating_sub(wall)))
    }

    /// Pending tasks, for tests and diagnostics.
    pub fn pending_task_count(&self) -> usize {
        self.tasks.lock().unwrap().len()
    }

    /// Run every task whose deadline is at or before `now`, each under its own
    /// callback budget, then sync state and side channels once as a handler
    /// call does. A failing task is dropped and its error returned; the others
    /// still run, and a failing `task.every` run keeps its schedule. Tasks
    /// queued while this runs wait for the next call.
    pub fn run_due_tasks(&mut self, now: Instant) -> Vec<ScriptError> {
        let mut errors = Vec::new();
        let task_due = self
            .tasks
            .lock()
            .unwrap()
            .next_deadline()
            .is_some_and(|due| due <= now);
        let clock_due = self
            .next_clock_deadline()
            .is_some_and(|due| due <= now);
        if !task_due && !clock_due {
            return errors;
        }
        if let Err(error) = self.ensure_initialized() {
            self.tasks.lock().unwrap().clear();
            errors.push(error);
            return errors;
        }
        let lua = self.lua().clone();
        let due = self.tasks.lock().unwrap().due(now);
        for key @ (_, id) in due {
            let Some(body) = self.tasks.lock().unwrap().take_due(key) else {
                continue;
            };
            let guard = self.begin_callback();
            let result = match body {
                TaskBody::Call(key) => lua
                    .registry_value::<Function>(&key)
                    .and_then(|callback| lua.create_thread(callback))
                    .and_then(|thread| {
                        drive(&lua, &self.tasks, thread, MultiValue::new(), Some(id)).map(|_| ())
                    }),
                TaskBody::Resume(key) => lua.registry_value::<Thread>(&key).and_then(|thread| {
                    drive(&lua, &self.tasks, thread, MultiValue::new(), Some(id)).map(|_| ())
                }),
                TaskBody::Every(mut repeating) => {
                    // Requeued before the run, so a failing run still repeats
                    // and a run that cancels its own handle stops the task.
                    let callback = lua.registry_value::<Function>(&repeating.callback);
                    repeating.advance(now);
                    self.tasks.lock().unwrap().requeue(id, repeating);
                    callback.and_then(|callback| callback.call::<()>(()))
                }
            };
            match result {
                Ok(()) => {
                    if let Err(limit) = guard.finish() {
                        errors.push(ScriptError::ResourceLimit(limit));
                    }
                }
                Err(error) => {
                    drop(guard);
                    errors.push(map_lua_error(error));
                }
            }
        }
        self.sync_state_from_lua();
        self.sync_side_channels();
        errors
    }
}

use crate::context::tasks::{AwaitedCall, realm_await_function};
use mlua::{Function, Lua, LuaSerdeExt, Table};
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::{
    Arc, Condvar, LazyLock, Mutex,
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
};
use std::time::Duration;
use tokio::sync::Notify;

static ACTIVE_HOST_WORKERS: AtomicUsize = AtomicUsize::new(0);
static NEXT_OPERATION: AtomicU64 = AtomicU64::new(1);
const MAX_HOST_WORKERS: usize = 64;
static HOST_WORKERS: LazyLock<Arc<WorkerPool>> =
    LazyLock::new(|| Arc::new(WorkerPool::new("mesh-host-io", HOST_WORKER_IDLE_EXIT)));
/// A host I/O thread with no work for this long exits; steady pollers keep
/// theirs alive, so an operation reuses a thread instead of starting one.
const HOST_WORKER_IDLE_EXIT: Duration = Duration::from_secs(30);
/// Wakes rotate through every waiting thread, so without this bound steady
/// traffic keeps all the threads one burst started.
const MAX_IDLE_WORKERS: usize = 4;

type Outcome = Result<Value, String>;

#[derive(Default)]
pub(super) struct TaskIo {
    closed: AtomicBool,
    completed: Mutex<Vec<u64>>,
    pub(super) wakeup: Arc<Notify>,
}

impl TaskIo {
    pub(super) fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.completed.lock().unwrap().clear();
    }

    pub(super) fn drain_completed(&self) -> Vec<u64> {
        std::mem::take(&mut *self.completed.lock().unwrap())
    }

    pub(super) fn ready(
        lua: &Lua,
        value: Value,
        resources: crate::policy::ResourceBudget,
    ) -> mlua::Result<Table> {
        ticket(
            lua,
            NEXT_OPERATION.fetch_add(1, Ordering::Relaxed),
            Arc::new(Mutex::new(Some(Ok(value)))),
            resources,
        )
    }

    pub(super) fn spawn(
        self: &Arc<Self>,
        lua: &Lua,
        resources: crate::policy::ResourceBudget,
        operation: impl FnOnce() -> Outcome + Send + 'static,
    ) -> mlua::Result<Table> {
        if self.closed.load(Ordering::Acquire) {
            return Err(mlua::Error::runtime("backend task I/O is shut down"));
        }
        ACTIVE_HOST_WORKERS
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |active| {
                (active < MAX_HOST_WORKERS).then_some(active + 1)
            })
            .map_err(|_| mlua::Error::runtime("backend host I/O worker limit reached"))?;
        let id = NEXT_OPERATION.fetch_add(1, Ordering::Relaxed);
        let outcome = Arc::new(Mutex::new(None::<Outcome>));
        let result = Arc::clone(&outcome);
        let owner = Arc::clone(self);
        let submitted = HOST_WORKERS.submit(Box::new(move || {
            struct OperationGuard;
            impl Drop for OperationGuard {
                fn drop(&mut self) {
                    ACTIVE_HOST_WORKERS.fetch_sub(1, Ordering::AcqRel);
                }
            }
            let _guard = OperationGuard;
            if owner.closed.load(Ordering::Acquire) {
                return;
            }
            let value = std::panic::catch_unwind(std::panic::AssertUnwindSafe(operation))
                .unwrap_or_else(|_| Err("backend host I/O worker panicked".into()));
            let mut completed = owner.completed.lock().unwrap();
            if owner.closed.load(Ordering::Acquire) {
                return;
            }
            *result.lock().unwrap() = Some(value);
            completed.push(id);
            drop(completed);
            owner.wakeup.notify_one();
        }));
        if let Err(error) = submitted {
            ACTIVE_HOST_WORKERS.fetch_sub(1, Ordering::AcqRel);
            return Err(mlua::Error::external(error));
        }
        ticket(lua, id, outcome, resources)
    }
}

type Job = Box<dyn FnOnce() + Send>;

/// Threads reused across blocking host operations. A job goes to an idle
/// thread when one is free and otherwise starts a new one, so a job never
/// waits behind another; the caller bounds how many run at once.
struct WorkerPool {
    name: &'static str,
    idle_exit: Duration,
    state: Mutex<PoolState>,
    available: Condvar,
}

#[derive(Default)]
struct PoolState {
    queue: VecDeque<Job>,
    idle: usize,
    threads: usize,
}

impl WorkerPool {
    fn new(name: &'static str, idle_exit: Duration) -> Self {
        Self {
            name,
            idle_exit,
            state: Mutex::default(),
            available: Condvar::new(),
        }
    }

    fn submit(self: &Arc<Self>, job: Job) -> std::io::Result<()> {
        let mut state = self.state.lock().unwrap();
        if state.idle > state.queue.len() {
            state.queue.push_back(job);
            self.available.notify_one();
            return Ok(());
        }
        state.threads += 1;
        drop(state);
        let pool = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name(self.name.to_string())
            .spawn(move || {
                run_job(job);
                pool.work();
            });
        if let Err(error) = spawned {
            self.state.lock().unwrap().threads -= 1;
            return Err(error);
        }
        Ok(())
    }

    fn work(&self) {
        let mut state = self.state.lock().unwrap();
        loop {
            if let Some(job) = state.queue.pop_front() {
                drop(state);
                run_job(job);
                state = self.state.lock().unwrap();
                continue;
            }
            if state.idle >= MAX_IDLE_WORKERS {
                state.threads -= 1;
                return;
            }
            state.idle += 1;
            let (next, wait) = self
                .available
                .wait_timeout(state, self.idle_exit)
                .unwrap();
            state = next;
            state.idle -= 1;
            if wait.timed_out() && state.queue.is_empty() {
                state.threads -= 1;
                return;
            }
        }
    }

    #[cfg(test)]
    fn threads(&self) -> usize {
        self.state.lock().unwrap().threads
    }
}

fn run_job(job: Job) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
}

fn ticket(
    lua: &Lua,
    id: u64,
    outcome: Arc<Mutex<Option<Outcome>>>,
    resources: crate::policy::ResourceBudget,
) -> mlua::Result<Table> {
    let ticket = lua.create_table()?;
    ticket.set("__mesh_awaited_call", lua.create_userdata(AwaitedCall::unleased(id))?)?;
    let snapshot = Arc::new(Mutex::new(None::<Table>));
    ticket.set(
        "poll",
        lua.create_function(move |lua, ()| {
            if let Some(snapshot) = snapshot.lock().unwrap().as_ref() {
                return Ok(snapshot.clone());
            }
            let mut outcome = outcome.lock().unwrap();
            let result = lua.create_table()?;
            result.set("done", outcome.is_some())?;
            if let Some(value) = outcome.take() {
                match value {
                    Ok(value) => {
                        let bytes = resources
                            .validate_json(&value, "backend host operation")
                            .map_err(|error| mlua::Error::external(error.to_string()))?;
                        resources
                            .reserve_output(bytes)
                            .map_err(|error| mlua::Error::external(error.to_string()))?;
                        result.set("result", lua.to_value(&value)?)?;
                    }
                    Err(error) => result.set("error", error)?,
                }
                *snapshot.lock().unwrap() = Some(result.clone());
            }
            Ok(result)
        })?,
    )?;
    Ok(ticket)
}

/// Suspend a task on a host operation; synchronous callback callers retain
/// their existing behavior. Worker results are converted only on the VM thread.
pub(super) fn yielding_host_function(
    lua: &Lua,
    blocking: Function,
    start: Function,
) -> mlua::Result<Function> {
    let await_fn = realm_await_function(lua)?;
    crate::policy::load_cached(
        lua,
        r#"
local blocking, start, await = ...
return function(...)
    if not coroutine.isyieldable() then return blocking(...) end
    local result = await(start(...))
    if result.error then error(result.error, 2) end
    return result.result
end
"#,
    )
    .set_name("=backend.host-operation")
    .call((blocking, start, await_fn))
}

pub(super) fn read_file(path: &str, limit: usize) -> Value {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let result = (|| -> Result<String, String> {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(path)
            .map_err(|error| error.to_string())?;
        if !file
            .metadata()
            .map_err(|error| error.to_string())?
            .is_file()
        {
            return Err("mesh.read_file requires a regular file".into());
        }
        let mut bytes = Vec::new();
        file.take(limit.saturating_add(1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        if bytes.len() > limit {
            return Err(format!("file exceeds {limit} bytes"));
        }
        String::from_utf8(bytes).map_err(|error| error.to_string())
    })();
    match result {
        Ok(contents) => serde_json::json!({"success": true, "contents": contents, "error": ""}),
        Err(error) => serde_json::json!({"success": false, "contents": "", "error": error}),
    }
}

#[cfg(test)]
pub(super) fn active_workers() -> usize {
    ACTIVE_HOST_WORKERS.load(Ordering::Acquire)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Instant;

    fn wait_until(condition: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !condition() {
            assert!(Instant::now() < deadline, "condition not reached");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn pool_reuses_an_idle_thread_and_retires_it_after_the_idle_period() {
        let pool = Arc::new(WorkerPool::new("test-pool", Duration::from_millis(200)));
        let (sender, receiver) = mpsc::channel();
        let mut threads = Vec::new();
        for _ in 0..3 {
            let sender = sender.clone();
            pool.submit(Box::new(move || sender.send(std::thread::current().id()).unwrap()))
                .unwrap();
            threads.push(receiver.recv_timeout(Duration::from_secs(2)).unwrap());
            wait_until(|| pool.state.lock().unwrap().idle == 1);
        }
        assert!(threads.windows(2).all(|pair| pair[0] == pair[1]));
        assert_eq!(pool.threads(), 1);
        wait_until(|| pool.threads() == 0);
    }

    #[test]
    fn pool_keeps_a_bounded_number_of_threads_after_a_burst() {
        let pool = Arc::new(WorkerPool::new("test-pool", Duration::from_secs(60)));
        let burst = MAX_IDLE_WORKERS * 3;
        let gate = Arc::new(std::sync::Barrier::new(burst + 1));
        for _ in 0..burst {
            let gate = Arc::clone(&gate);
            pool.submit(Box::new(move || {
                gate.wait();
            }))
            .unwrap();
        }
        assert_eq!(pool.threads(), burst);
        gate.wait();
        wait_until(|| pool.threads() == MAX_IDLE_WORKERS);
    }

    #[test]
    fn pool_starts_a_thread_for_each_job_that_finds_none_idle() {
        let pool = Arc::new(WorkerPool::new("test-pool", Duration::from_secs(5)));
        let (release, hold) = mpsc::channel::<()>();
        let hold = Arc::new(Mutex::new(hold));
        let (started, receiver) = mpsc::channel();
        for _ in 0..3 {
            let (hold, started) = (Arc::clone(&hold), started.clone());
            pool.submit(Box::new(move || {
                started.send(()).unwrap();
                let _ = hold.lock().unwrap().recv();
            }))
            .unwrap();
        }
        for _ in 0..3 {
            receiver.recv_timeout(Duration::from_secs(2)).unwrap();
        }
        assert_eq!(pool.threads(), 3);
        drop(release);
        wait_until(|| pool.state.lock().unwrap().idle == 3);
        pool.submit(Box::new(|| panic!("a panicking job keeps its thread"))).unwrap();
        wait_until(|| pool.state.lock().unwrap().idle == 3);
        assert_eq!(pool.threads(), 3);
    }
}

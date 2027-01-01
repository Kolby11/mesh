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

pub(super) fn write_file(path: &str, content: &[u8]) -> Value {
    use std::io::Write;
    let result = (|| -> Result<(), String> {
        let target = std::path::Path::new(path);
        let parent = target
            .parent()
            .ok_or_else(|| "mesh.write_file requires a file path with a parent directory".to_string())?;
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = NEXT_OPERATION.fetch_add(1, Ordering::Relaxed);
        let tmp_path = parent.join(format!(".mesh-tmp-{}-{}-{}", std::process::id(), seq, nonce));
        let write_result = (|| -> Result<(), std::io::Error> {
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp_path)?;
            file.write_all(content)?;
            file.sync_all()?;
            Ok(())
        })();
        if let Err(error) = write_result {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(error.to_string());
        }
        if let Err(error) = std::fs::rename(&tmp_path, target) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(error.to_string());
        }
        Ok(())
    })();
    match result {
        Ok(()) => serde_json::json!({"success": true, "error": ""}),
        Err(error) => serde_json::json!({"success": false, "error": error}),
    }
}

pub(super) fn remove_file(path: &str) -> Value {
    match std::fs::remove_file(path) {
        Ok(()) => serde_json::json!({"success": true, "error": ""}),
        Err(error) => serde_json::json!({"success": false, "error": error.to_string()}),
    }
}

pub(super) fn list_dir(path: &str) -> Value {
    let result = (|| -> Result<Vec<Value>, String> {
        let mut entries = Vec::new();
        for entry in std::fs::read_dir(path).map_err(|error| error.to_string())? {
            let entry = entry.map_err(|error| error.to_string())?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let full_path = entry.path().to_string_lossy().into_owned();
            let file_type = entry.file_type().map_err(|error| error.to_string())?;
            let is_symlink = file_type.is_symlink();
            let (is_dir, is_file) = if is_symlink {
                match std::fs::metadata(entry.path()) {
                    Ok(meta) => (meta.is_dir(), meta.is_file()),
                    Err(_) => (false, false),
                }
            } else {
                (file_type.is_dir(), file_type.is_file())
            };
            entries.push(serde_json::json!({
                "name": name,
                "path": full_path,
                "is_dir": is_dir,
                "is_file": is_file,
                "is_symlink": is_symlink,
            }));
        }
        entries.sort_by(|a, b| {
            a["name"]
                .as_str()
                .unwrap_or("")
                .cmp(b["name"].as_str().unwrap_or(""))
        });
        Ok(entries)
    })();
    match result {
        Ok(entries) => serde_json::json!({"success": true, "entries": entries, "error": ""}),
        Err(error) => serde_json::json!({"success": false, "entries": [], "error": error}),
    }
}

pub(super) fn stat(path: &str) -> Value {
    match std::fs::symlink_metadata(path) {
        Ok(sym_meta) => {
            let is_symlink = sym_meta.is_symlink();
            let target_meta = if is_symlink {
                std::fs::metadata(path).ok()
            } else {
                None
            };
            let meta = target_meta.as_ref().unwrap_or(&sym_meta);
            let modified_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64);
            serde_json::json!({
                "success": true,
                "exists": true,
                "is_dir": meta.is_dir(),
                "is_file": meta.is_file(),
                "is_symlink": is_symlink,
                "size": meta.len(),
                "modified_ms": modified_ms,
                "error": "",
            })
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => serde_json::json!({
            "success": true,
            "exists": false,
            "is_dir": false,
            "is_file": false,
            "is_symlink": false,
            "size": 0,
            "modified_ms": null,
            "error": "",
        }),
        Err(error) => serde_json::json!({
            "success": false,
            "exists": false,
            "is_dir": false,
            "is_file": false,
            "is_symlink": false,
            "size": 0,
            "modified_ms": null,
            "error": error.to_string(),
        }),
    }
}

pub(super) fn image_thumbnail(
    src_path: &str,
    dst_path: &str,
    max_width: u32,
    max_height: u32,
) -> Value {
    let target_w = max_width.clamp(1, 4096);
    let target_h = max_height.clamp(1, 4096);
    let result = (|| -> Result<(u32, u32, String), String> {
        let reader = image::io::Reader::open(src_path)
            .map_err(|error| error.to_string())?
            .with_guessed_format()
            .map_err(|error| error.to_string())?;
        let decoded = reader.decode().map_err(|error| error.to_string())?;
        let thumb = decoded.resize_to_fill(
            target_w,
            target_h,
            image::imageops::FilterType::Triangle,
        );
        let rgb = thumb.to_rgb8();
        let (mut r_sum, mut g_sum, mut b_sum, mut count) = (0u64, 0u64, 0u64, 0u64);
        for pixel in rgb.pixels() {
            r_sum += pixel[0] as u64;
            g_sum += pixel[1] as u64;
            b_sum += pixel[2] as u64;
            count += 1;
        }
        let dominant_hex = if count > 0 {
            format!(
                "#{:02x}{:02x}{:02x}",
                (r_sum / count) as u8,
                (g_sum / count) as u8,
                (b_sum / count) as u8
            )
        } else {
            "#000000".to_owned()
        };

        let dst = std::path::Path::new(dst_path);
        let parent = dst
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;

        let unique = NEXT_OPERATION.fetch_add(1, Ordering::Relaxed);
        let tmp_name = format!(
            ".thumb-{}-{}.tmp",
            std::process::id(),
            unique
        );
        let tmp_path = parent.join(tmp_name);
        let write_result = (|| -> Result<(), String> {
            let file = std::fs::File::create(&tmp_path).map_err(|error| error.to_string())?;
            let mut writer = std::io::BufWriter::new(file);
            let is_png = dst
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("png"));
            if is_png {
                thumb
                    .write_to(&mut writer, image::ImageOutputFormat::Png)
                    .map_err(|error| error.to_string())?;
            } else {
                let mut encoder =
                    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut writer, 82);
                encoder
                    .encode_image(&rgb)
                    .map_err(|error| error.to_string())?;
            }
            Ok(())
        })();
        if let Err(error) = write_result {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(error);
        }
        if let Err(error) = std::fs::rename(&tmp_path, dst) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(error.to_string());
        }
        Ok((rgb.width(), rgb.height(), dominant_hex))
    })();

    match result {
        Ok((width, height, dominant_hex)) => serde_json::json!({
            "success": true,
            "path": dst_path,
            "width": width,
            "height": height,
            "dominant_hex": dominant_hex,
            "error": "",
        }),
        Err(error) => serde_json::json!({
            "success": false,
            "path": "",
            "width": 0,
            "height": 0,
            "dominant_hex": "",
            "error": error,
        }),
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

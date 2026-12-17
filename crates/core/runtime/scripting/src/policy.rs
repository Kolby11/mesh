//! The single resource policy used by every Luau realm.
//!
//! `mlua` owns the interpreter, but it does not know about MESH host queues,
//! storage, or subprocesses.  This module keeps those limits beside the Luau
//! sandbox and exposes one small broker to the frontend and backend adapters.

use mesh_core_runtime::SandboxConfig;
use mlua::{Compiler, Lua, VmState};
use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceKind {
    Instruction,
    FrameTime,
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
            frame_check_after: AtomicU64::new(FRAME_CLOCK_PAUSED),
            frame_cpu_start: AtomicU64::new(0),
            frame_accumulated_us: AtomicU64::new(0),
            frame_pause_depth: AtomicU32::new(0),
        }
    }
}

/// A cloneable broker for resources owned by one Luau realm.
#[derive(Debug, Clone)]
pub(crate) struct ResourceBudget {
    config: SandboxConfig,
    counters: Arc<ResourceCounters>,
}

impl ResourceBudget {
    pub(crate) fn new(config: SandboxConfig) -> Self {
        Self {
            config,
            counters: Arc::new(ResourceCounters::default()),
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

    pub(crate) fn begin_callback(&self) -> ExecutionGuard {
        if self.counters.callback_depth.fetch_add(1, Ordering::AcqRel) == 0 {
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
        ExecutionGuard {
            budget: self.clone(),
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

    /// Pause the frame-time clock for the duration of a blocking host
    /// operation (for example waiting on a child process), which already has
    /// its own timeout. `frame_budget_us` bounds the script's own CPU time
    /// per callback, not time spent blocked on a host operation the sandbox
    /// separately times out.
    pub(crate) fn pause_frame_clock(&self) -> FramePause {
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
    pub(crate) fn checkpoint(&self) -> Result<(), ResourceLimit> {
        if self.counters.callback_depth.load(Ordering::Acquire) == 0 {
            return Ok(());
        }
        let previous = self
            .counters
            .remaining_instructions
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |remaining| {
                Some(remaining.saturating_sub(1))
            })
            .unwrap_or(0);
        if previous == 0 {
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
        Ok(())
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
        if self
            .budget
            .counters
            .frame_pause_depth
            .fetch_sub(1, Ordering::AcqRel)
            == 1
        {
            let accumulated = self
                .budget
                .counters
                .frame_accumulated_us
                .load(Ordering::Acquire);
            self.budget.open_frame_window(accumulated);
        }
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

fn thread_cpu_us() -> u64 {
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

/// An execution window. Nested host calls share the outer window, so one
/// callback cannot reset its own instruction or output budget by re-entering
/// the host.
#[derive(Debug)]
pub(crate) struct ExecutionGuard {
    budget: ResourceBudget,
    _thread_bound: PhantomData<Rc<()>>,
}

impl Drop for ExecutionGuard {
    fn drop(&mut self) {
        if self
            .budget
            .counters
            .callback_depth
            .fetch_sub(1, Ordering::AcqRel)
            == 1
        {
            let callback_output = self
                .budget
                .counters
                .callback_output
                .swap(0, Ordering::AcqRel);
            self.budget.release_aggregate(callback_output);
        }
    }
}

/// Interpreter policy plus the host-resource broker for one realm.
#[derive(Debug, Clone)]
pub(crate) struct RuntimePolicy {
    budget: ResourceBudget,
}

impl RuntimePolicy {
    pub(crate) fn new(config: SandboxConfig) -> Self {
        Self {
            budget: ResourceBudget::new(config),
        }
    }

    pub(crate) fn default() -> Self {
        Self::new(SandboxConfig::default())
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
        install_os_date(lua)?;
        install_os_time(lua)?;
        lua.sandbox(true)?;
        lua.set_memory_limit(self.budget.config().memory_limit as usize)?;
        let budget = self.budget.clone();
        lua.set_interrupt(move |_| {
            budget
                .checkpoint()
                .map(|_| VmState::Continue)
                .map_err(|limit| mlua::Error::RuntimeError(limit.to_string()))
        });
        Ok(())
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

/// Bytecode for component sources compiled with [`sandbox_compiler`]. A
/// component's source is compiled each time an instance mounts (a Settings
/// page every time it opens), so equal sources share one compilation.
/// `None` when the source does not compile; loading it as text then reports
/// the error with the chunk's name.
pub(crate) fn cached_bytecode(source: &str) -> Option<std::sync::Arc<[u8]>> {
    use std::collections::HashMap;
    use std::hash::{Hash, Hasher};
    use std::sync::{Arc, Mutex, OnceLock};
    const MAX_ENTRIES: usize = 512;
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

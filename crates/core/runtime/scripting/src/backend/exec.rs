use crate::policy::{ResourceBudget, ResourceLimit};
use mlua::{Lua, Value as LuaValue};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// How long pipes are still read once the direct child has exited or been
/// killed. A descendant that keeps a pipe open longer loses the rest of its
/// output rather than holding the caller, its child budget or shutdown.
const PIPE_DRAIN_GRACE: Duration = Duration::from_millis(100);
/// Upper bound on [`ExecService::shutdown`] waiting for running commands. A
/// command observes cancellation within one poll interval and then spends at
/// most [`PIPE_DRAIN_GRACE`] draining; this covers a kill that is slow to reap.
const SHUTDOWN_REAP_LIMIT: Duration = Duration::from_secs(2);

/// Locale for every exec child unless the call asks for another one.
/// Providers parse tool output, which must not follow the user's locale:
/// `upower -i` under `LC_ALL=sk_SK` prints `63,14 Wh`.
pub(super) const CHILD_LOCALE: (&str, &str) = ("LC_ALL", "C.UTF-8");

/// Grants the `locale` option of `mesh.exec` / `mesh.exec_stream`, for tools
/// whose output is shown to the user rather than parsed.
pub(super) const EXEC_LOCALE_CAPABILITY: &str = "exec.locale";

/// The locale an exec child runs in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum ExecLocale {
    /// `LC_ALL=C.UTF-8`, so output parses the same on every host.
    #[default]
    Neutral,
    /// The shell's own environment, untouched.
    Inherit,
    /// `LC_ALL` set to a validated POSIX locale name such as `sk_SK.UTF-8`.
    Named(String),
}

impl ExecLocale {
    /// Parse the script-facing option: `"inherit"`, `"C.UTF-8"`, or a locale
    /// name of letters, digits and `_ . @ -`, at most 64 bytes.
    pub(super) fn parse(value: &str) -> Result<Self, String> {
        match value {
            "inherit" => Ok(Self::Inherit),
            "C.UTF-8" => Ok(Self::Neutral),
            name if !name.is_empty()
                && name.len() <= 64
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_.@-".contains(&byte)) =>
            {
                Ok(Self::Named(name.to_string()))
            }
            other => Err(format!("invalid exec locale '{other}'")),
        }
    }

    /// The `LC_ALL` value the child gets, or `None` to leave the shell's.
    pub(super) fn lc_all(&self) -> Option<&str> {
        match self {
            Self::Neutral => Some(CHILD_LOCALE.1),
            Self::Inherit => None,
            Self::Named(name) => Some(name),
        }
    }
}
const EXEC_ARGV_PREFIX: &str = "exec.argv:";
const EXEC_STDIN_PREFIX: &str = "exec.stdin:";

/// Largest `stdin` a call may pass. It is meant for a secret or a short
/// document, not for streaming.
const MAX_STDIN_BYTES: usize = 64 * 1024;

/// Longest deadline a call may ask for with `timeout_ms`.
pub(super) const MAX_TIMEOUT_MS: u64 = 120_000;

/// Bytes for a child's standard input. They may be a passphrase, so they are
/// overwritten when dropped and never formatted.
pub(super) struct ExecInput(Vec<u8>);

impl ExecInput {
    pub(super) fn new(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_STDIN_BYTES {
            return Err(format!("exec stdin exceeds {MAX_STDIN_BYTES} bytes"));
        }
        Ok(Self(bytes.to_vec()))
    }
}

impl std::fmt::Debug for ExecInput {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ExecInput(redacted)")
    }
}

impl Drop for ExecInput {
    fn drop(&mut self) {
        for byte in &mut self.0 {
            // SAFETY: `byte` is a valid, exclusively borrowed location. The
            // volatile write survives dead-store elimination.
            unsafe { std::ptr::write_volatile(byte, 0) };
        }
        std::sync::atomic::compiler_fence(Ordering::SeqCst);
    }
}

/// What a call chooses besides the program and its arguments.
#[derive(Debug, Default)]
pub(super) struct ExecOptions {
    pub(super) locale: ExecLocale,
    pub(super) stdin: Option<ExecInput>,
    /// Replaces the module's default child deadline.
    pub(super) timeout: Option<Duration>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ArgumentPattern {
    Exact(String),
    Glob(String),
    Any,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ExecutableRule {
    canonical_path: PathBuf,
    /// Whether the rule permits calls that pass input, or those that do not.
    stdin: bool,
    arguments: Option<Vec<ArgumentPattern>>,
}

/// The executable policy attached to one backend generation.
///
/// Executable grants are deliberately not inferred from a file name. A grant
/// has the form `exec.argv:<program>:<json-array>` where `<program>` is
/// resolved once to its canonical path and each argument is matched exactly or
/// by an explicit `*` glob. An in-argument `*` matches only a restricted
/// character set, and interpreter grants whose wildcards reach code are
/// refused. A bare `*` argument matches one value, while a JSON
/// `*` in place of the array opts into any argument list. A call that passes
/// input needs an `exec.stdin:<program>:<json-array>` grant instead, so an
/// `exec.argv` grant never lets a module write to the program. `exec.command`
/// remains the explicit, high-risk unrestricted override.
#[derive(Debug, Clone, Default)]
pub(super) struct ExecutableCapabilityPolicy {
    allow_all: bool,
    rules: Vec<ExecutableRule>,
}

impl ExecutableCapabilityPolicy {
    pub(super) fn new(capabilities: &HashSet<String>) -> Self {
        let mut policy = Self {
            allow_all: capabilities.contains("exec.command"),
            rules: Vec::new(),
        };
        for capability in capabilities {
            if let Some(rule) = parse_executable_rule(capability) {
                policy.rules.push(rule);
            }
        }
        policy
    }

    pub(super) fn allows(&self, program: &str, args: &[String], stdin: bool) -> bool {
        self.allow_all || self.find_rule(program, args, stdin).is_some()
    }

    pub(super) fn canonical_launch_program(
        &self,
        program: &str,
        args: &[String],
        stdin: bool,
    ) -> Option<String> {
        self.find_rule(program, args, stdin)
            .map(|rule| rule.canonical_path.to_string_lossy().into_owned())
    }

    pub(super) fn missing_capability(
        &self,
        program: &str,
        args: &[String],
        stdin: bool,
    ) -> Option<String> {
        (!self.allows(program, args, stdin))
            .then(|| required_exec_capability(program, args, stdin))
    }

    fn find_rule(&self, program: &str, args: &[String], stdin: bool) -> Option<&ExecutableRule> {
        let canonical_path = canonical_program_path(program)?;
        self.rules.iter().find(|rule| {
            rule.stdin == stdin
                && rule.canonical_path == canonical_path
                && rule
                    .arguments
                    .as_ref()
                    .is_none_or(|patterns| arguments_match(patterns, args))
        })
    }
}

fn parse_executable_rule(capability: &str) -> Option<ExecutableRule> {
    let (program, arguments, stdin, error) = if let Some((program, arguments)) =
        mesh_core_capability::parse_exec_stdin_capability(capability)
    {
        let error = mesh_core_capability::exec_stdin_grant_error(&program, &arguments);
        (program, Some(arguments), true, error)
    } else {
        let (program, arguments) = mesh_core_capability::parse_exec_argv_capability(capability)?;
        let error = mesh_core_capability::exec_argv_grant_error(&program, arguments.as_deref());
        (program, arguments, false, error)
    };
    if error.is_some() {
        return None;
    }
    let arguments = arguments.map(|arguments| {
        arguments
            .into_iter()
            .map(|argument| {
                if argument == "*" {
                    ArgumentPattern::Any
                } else if argument.contains('*') {
                    ArgumentPattern::Glob(argument)
                } else {
                    ArgumentPattern::Exact(argument)
                }
            })
            .collect()
    });
    Some(ExecutableRule {
        canonical_path: canonical_program_path(&program)?,
        stdin,
        arguments,
    })
}

fn arguments_match(patterns: &[ArgumentPattern], args: &[String]) -> bool {
    patterns.len() == args.len()
        && patterns
            .iter()
            .zip(args)
            .all(|(pattern, argument)| match pattern {
                ArgumentPattern::Exact(expected) => expected == argument,
                ArgumentPattern::Glob(pattern) => glob_match(pattern, argument),
                ArgumentPattern::Any => true,
            })
}

/// Match an in-argument glob. Each `*` matches only characters that cannot
/// end the literal around it; see `exec_argv_glob_char_allowed`.
fn glob_match(pattern: &str, value: &str) -> bool {
    let Some((prefix, rest)) = pattern.split_once('*') else {
        return pattern == value;
    };
    let Some(value) = value.strip_prefix(prefix) else {
        return false;
    };
    let mut end = 0;
    loop {
        if glob_match(rest, &value[end..]) {
            return true;
        }
        let Some(next) = value[end..].chars().next() else {
            return false;
        };
        if !mesh_core_capability::exec_argv_glob_char_allowed(next) {
            return false;
        }
        end += next.len_utf8();
    }
}

fn canonical_program_path(program: &str) -> Option<PathBuf> {
    if program.is_empty() || program.contains('\0') {
        return None;
    }
    let candidate = if Path::new(program).components().count() > 1 {
        PathBuf::from(program)
    } else {
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path)
            .map(|directory| directory.join(program))
            .find(|candidate| {
                fs::metadata(candidate)
                    .is_ok_and(|metadata| metadata.is_file() && is_executable(&metadata))
            })?
    };
    let canonical = fs::canonicalize(candidate).ok()?;
    let metadata = fs::metadata(&canonical).ok()?;
    if !metadata.is_file() || !is_executable(&metadata) {
        return None;
    }
    Some(canonical)
}

#[cfg(unix)]
fn is_executable(metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;

    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_metadata: &fs::Metadata) -> bool {
    true
}

fn required_exec_capability(program: &str, args: &[String], stdin: bool) -> String {
    let canonical_program = canonical_program_path(program)
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|| program.to_string());
    let arguments = serde_json::to_string(args).unwrap_or_else(|_| "[]".to_string());
    let prefix = if stdin { EXEC_STDIN_PREFIX } else { EXEC_ARGV_PREFIX };
    format!("{prefix}{canonical_program}:{arguments}")
}

#[derive(Debug, Clone)]
struct ExecOutcome {
    success: bool,
    stdout: String,
    stderr: String,
    code: Option<i32>,
}

#[derive(Debug, Default)]
struct ExecServiceState {
    next_job: u64,
    shutting_down: bool,
    jobs: HashMap<u64, Arc<AtomicBool>>,
}

/// Runs the commands of one backend generation and cancels them at shutdown.
///
/// Each command runs on its caller's thread: the backend VM thread for a
/// synchronous `mesh.exec`, or a host I/O worker for a suspended one. The
/// command enforces its own deadline and output limit and drains its pipes
/// for a bounded time, so neither the caller nor shutdown waits on a
/// descendant that outlives the child.
#[derive(Debug, Clone)]
pub(super) struct ExecService {
    state: Arc<(Mutex<ExecServiceState>, Condvar)>,
    resources: ResourceBudget,
}

#[derive(Debug)]
enum ExecRunError {
    Resource(ResourceLimit),
    Internal(String),
}

impl ExecService {
    pub(super) fn new(resources: ResourceBudget) -> Self {
        Self {
            state: Arc::default(),
            resources,
        }
    }

    #[cfg(test)]
    fn run(
        &self,
        program: &str,
        args: &[String],
        output_limit: usize,
        timeout: Duration,
    ) -> Result<ExecOutcome, ExecRunError> {
        let argv0 = Path::new(program)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(program);
        self.run_with_argv0(
            program,
            argv0,
            args,
            &ExecOptions::default(),
            output_limit,
            timeout,
        )
    }

    fn run_with_argv0(
        &self,
        program: &str,
        argv0: &str,
        args: &[String],
        options: &ExecOptions,
        output_limit: usize,
        timeout: Duration,
    ) -> Result<ExecOutcome, ExecRunError> {
        self.resources
            .acquire_child()
            .map_err(ExecRunError::Resource)?;
        let _child_budget = ChildBudgetGuard {
            resources: self.resources.clone(),
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let job_id = {
            let mut state = self.state.0.lock().unwrap();
            if state.shutting_down {
                return Err(ExecRunError::Internal(
                    "backend exec service is shutting down".to_string(),
                ));
            }
            state.next_job = state.next_job.wrapping_add(1).max(1);
            let job_id = state.next_job;
            state.jobs.insert(job_id, Arc::clone(&cancel));
            job_id
        };
        let _job = JobGuard {
            service: self,
            job_id,
        };
        run_bounded_command(program, argv0, args, options, output_limit, timeout, &cancel)
            .map_err(|error| ExecRunError::Internal(error.to_string()))
    }

    /// Cancel every running command of this backend generation and wait,
    /// bounded, until each has reaped its child.
    pub(super) fn shutdown(&self) {
        let (lock, finished) = &*self.state;
        let mut state = lock.lock().unwrap();
        state.shutting_down = true;
        for cancel in state.jobs.values() {
            cancel.store(true, Ordering::Release);
        }
        let deadline = Instant::now() + SHUTDOWN_REAP_LIMIT;
        while !state.jobs.is_empty() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                tracing::warn!(
                    running = state.jobs.len(),
                    "backend exec commands outlived shutdown"
                );
                return;
            }
            state = finished.wait_timeout(state, remaining).unwrap().0;
        }
    }
}

struct JobGuard<'a> {
    service: &'a ExecService,
    job_id: u64,
}

impl Drop for JobGuard<'_> {
    fn drop(&mut self) {
        let (lock, finished) = &*self.service.state;
        lock.lock().unwrap().jobs.remove(&self.job_id);
        finished.notify_all();
    }
}

struct ChildBudgetGuard {
    resources: ResourceBudget,
}

impl Drop for ChildBudgetGuard {
    fn drop(&mut self) {
        self.resources.release_child();
    }
}

pub(super) fn run_exec(
    lua: &Lua,
    program: &str,
    argv0: &str,
    args: &[String],
    options: &ExecOptions,
    service: &ExecService,
) -> mlua::Result<LuaValue> {
    let resources = &service.resources;
    let outcome = {
        let _frame_pause = resources.pause_frame_clock();
        let wait = || command_outcome(program, argv0, args, options, service);
        // Non-yielding Luau calls still wait synchronously, but Tokio can move
        // unrelated tasks to a replacement worker while the child runs.
        let outcome = match tokio::runtime::Handle::try_current() {
            Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
                tokio::task::block_in_place(wait)
            }
            _ => wait(),
        };
        outcome.map_err(mlua::Error::external)?
    };
    let output_size = outcome.stdout.len().saturating_add(outcome.stderr.len());
    resources
        .reserve_output(output_size)
        .map_err(|error| mlua::Error::external(error.to_string()))?;
    exec_outcome_to_lua(lua, outcome)
}

fn command_outcome(
    program: &str,
    argv0: &str,
    args: &[String],
    options: &ExecOptions,
    service: &ExecService,
) -> Result<ExecOutcome, String> {
    let resources = &service.resources;
    match service.run_with_argv0(
        program,
        argv0,
        args,
        options,
        resources.output_limit() as usize,
        options
            .timeout
            .unwrap_or_else(|| resources.child_process_timeout()),
    ) {
        Ok(outcome) => Ok(outcome),
        Err(ExecRunError::Resource(error)) => Err(error.to_string()),
        Err(ExecRunError::Internal(error)) => Ok(ExecOutcome {
            success: false,
            stdout: String::new(),
            stderr: error,
            code: None,
        }),
    }
}

pub(super) fn run_exec_json(
    program: &str,
    argv0: &str,
    args: &[String],
    options: &ExecOptions,
    service: &ExecService,
) -> Result<serde_json::Value, String> {
    let outcome = command_outcome(program, argv0, args, options, service)?;
    let mut value = serde_json::json!({ "success": outcome.success, "stdout": outcome.stdout, "stderr": outcome.stderr });
    if let Some(code) = outcome.code {
        value["code"] = code.into();
    }
    Ok(value)
}

pub(super) fn exec_denied_to_lua(
    lua: &Lua,
    program: &str,
    required: &str,
    resources: &ResourceBudget,
) -> mlua::Result<LuaValue> {
    let requirement = format!("without {required} or exec.command");
    let outcome = ExecOutcome {
        success: false,
        stdout: String::new(),
        stderr: format!("denied mesh.exec(\"{program}\") {requirement}"),
        code: None,
    };
    resources
        .reserve_output(outcome.stderr.len())
        .map_err(|error| mlua::Error::external(error.to_string()))?;
    exec_outcome_to_lua(lua, outcome)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Termination {
    Completed,
    TimedOut,
    Cancelled,
    OutputLimit,
}

fn run_bounded_command(
    program: &str,
    argv0: &str,
    args: &[String],
    options: &ExecOptions,
    output_limit: usize,
    timeout: Duration,
    cancel: &AtomicBool,
) -> std::io::Result<ExecOutcome> {
    let (mut child, output) = super::child_spawn::HelperCommand {
        program,
        argv0,
        args,
        env: options.locale.lc_all().map(|value| (CHILD_LOCALE.0, value)),
        stdin: options.stdin.is_some(),
        process_group: true,
    }
    .spawn()?;
    let mut input = match (output.stdin, &options.stdin) {
        (Some(fd), Some(input)) => Some(InputPipe::new(fd, &input.0)?),
        _ => None,
    };
    let mut pipes = [OutputPipe::new(output.stdout)?, OutputPipe::new(output.stderr)?];
    let started = Instant::now();
    let mut remaining_output = output_limit;
    let mut overflowed = false;
    let mut termination = Termination::Completed;
    let mut status = None;
    let mut drain_until = None;
    loop {
        if status.is_none() {
            let stop = if overflowed {
                Some(Termination::OutputLimit)
            } else if cancel.load(Ordering::Acquire) {
                Some(Termination::Cancelled)
            } else if started.elapsed() >= timeout {
                Some(Termination::TimedOut)
            } else {
                None
            };
            status = match stop {
                Some(stop) => {
                    termination = stop;
                    child.kill();
                    Some(child.wait()?)
                }
                None => child.try_wait()?,
            };
            if status.is_some() {
                drain_until = Some(Instant::now() + PIPE_DRAIN_GRACE);
            }
        }
        let open = pipes.iter().any(OutputPipe::is_open);
        let wait = match drain_until {
            Some(_) if !open || overflowed => break,
            Some(until) => match until.checked_duration_since(Instant::now()) {
                Some(remaining) if !remaining.is_zero() => remaining,
                _ => break,
            },
            None => CANCEL_CHECK
                .min(timeout.saturating_sub(started.elapsed()))
                .max(MIN_POLL),
        };
        let exit_fd = status.is_none().then(|| child.exit_fd());
        poll_pipes(&pipes, input.as_ref(), exit_fd, wait);
        if input.as_mut().is_some_and(InputPipe::write_available) {
            input = None;
        }
        for pipe in &mut pipes {
            let read = pipe.read_available(remaining_output);
            remaining_output -= read.kept;
            overflowed |= read.overflowed;
        }
    }
    if overflowed && termination == Termination::Completed {
        termination = Termination::OutputLimit;
    }
    let status = status.expect("the loop exits only after the child is reaped");
    let [stdout, stderr] = pipes;
    let (mut stdout, mut stderr) = (stdout.output, stderr.output);

    let diagnostic = match termination {
        Termination::Completed => None,
        Termination::TimedOut => Some("process timed out"),
        Termination::Cancelled => Some("process cancelled"),
        Termination::OutputLimit => Some("process output exceeded budget"),
    };
    if let Some(diagnostic) = diagnostic {
        append_diagnostic(
            &mut stdout,
            &mut stderr,
            output_limit,
            diagnostic.as_bytes(),
        );
    }
    Ok(ExecOutcome {
        success: termination == Termination::Completed && status.success(),
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
        code: (termination == Termination::Completed)
            .then(|| status.code())
            .flatten(),
    })
}

/// How long one poll may sleep while the child runs, so cancellation and the
/// deadline are still observed.
const CANCEL_CHECK: Duration = Duration::from_millis(20);
const MIN_POLL: Duration = Duration::from_millis(1);

/// One nonblocking output pipe and the bytes kept from it. Closed at EOF, on
/// a read error, or when dropped with the command.
struct OutputPipe {
    file: Option<fs::File>,
    output: Vec<u8>,
}

struct PipeRead {
    kept: usize,
    overflowed: bool,
}

impl OutputPipe {
    fn new(fd: std::os::fd::OwnedFd) -> std::io::Result<Self> {
        set_nonblocking(&fd)?;
        Ok(Self {
            file: Some(fd.into()),
            output: Vec::new(),
        })
    }

    fn is_open(&self) -> bool {
        self.file.is_some()
    }

    /// Read what the pipe holds now, keeping at most `budget` bytes.
    fn read_available(&mut self, budget: usize) -> PipeRead {
        let mut read = PipeRead {
            kept: 0,
            overflowed: false,
        };
        let Some(file) = &mut self.file else {
            return read;
        };
        let mut buffer = [0_u8; 8 * 1024];
        loop {
            match file.read(&mut buffer) {
                Ok(0) => {
                    self.file = None;
                    break;
                }
                Ok(count) => {
                    let kept = count.min(budget - read.kept);
                    self.output.extend_from_slice(&buffer[..kept]);
                    read.kept += kept;
                    if kept < count {
                        read.overflowed = true;
                        break;
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => {
                    self.file = None;
                    break;
                }
            }
        }
        read
    }
}

/// The nonblocking write end of a child's input and the bytes still to send.
struct InputPipe<'a> {
    file: fs::File,
    pending: &'a [u8],
}

impl<'a> InputPipe<'a> {
    fn new(fd: std::os::fd::OwnedFd, pending: &'a [u8]) -> std::io::Result<Self> {
        set_nonblocking(&fd)?;
        Ok(Self {
            file: fd.into(),
            pending,
        })
    }

    /// Write what the pipe takes now. Returns whether to close it: everything
    /// was sent, or the child closed its end and wants no more.
    fn write_available(&mut self) -> bool {
        while !self.pending.is_empty() {
            match self.file.write(self.pending) {
                Ok(0) => return true,
                Ok(count) => self.pending = &self.pending[count..],
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return false,
                Err(_) => return true,
            }
        }
        true
    }
}

fn set_nonblocking(fd: &std::os::fd::OwnedFd) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    let raw = fd.as_raw_fd();
    // SAFETY: fcntl on an open descriptor, without pointers.
    let flags = unsafe { libc::fcntl(raw, libc::F_GETFL) };
    if flags == -1 || unsafe { libc::fcntl(raw, libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Sleep until a pipe or the exit descriptor is ready, or `wait` elapses.
fn poll_pipes(
    pipes: &[OutputPipe],
    input: Option<&InputPipe<'_>>,
    exit: Option<std::os::fd::RawFd>,
    wait: Duration,
) {
    use std::os::fd::AsRawFd;
    let mut fds = Vec::with_capacity(4);
    if let Some(input) = input {
        fds.push(libc::pollfd {
            fd: input.file.as_raw_fd(),
            events: libc::POLLOUT,
            revents: 0,
        });
    }
    for pipe in pipes {
        if let Some(file) = &pipe.file {
            fds.push(libc::pollfd {
                fd: file.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
        }
    }
    if let Some(fd) = exit {
        fds.push(libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        });
    }
    let millis = wait.as_millis().clamp(1, libc::c_int::MAX as u128) as libc::c_int;
    // SAFETY: `fds` holds valid pollfds for the duration of the call.
    let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, millis) };
    if ready < 0 {
        std::thread::sleep(MIN_POLL);
    }
}

fn append_diagnostic(stdout: &mut Vec<u8>, stderr: &mut Vec<u8>, limit: usize, diagnostic: &[u8]) {
    let remaining = limit.saturating_sub(stdout.len().saturating_add(stderr.len()));
    if remaining == 0 {
        return;
    }
    let separator = if stderr.is_empty() { &[][..] } else { b"; " };
    let available = remaining.saturating_sub(separator.len());
    stderr.extend_from_slice(&separator[..separator.len().min(remaining)]);
    stderr.extend_from_slice(&diagnostic[..diagnostic.len().min(available)]);
}

fn exec_outcome_to_lua(lua: &Lua, outcome: ExecOutcome) -> mlua::Result<LuaValue> {
    let table = lua.create_table()?;
    table.set("success", outcome.success)?;
    table.set("stdout", outcome.stdout)?;
    table.set("stderr", outcome.stderr)?;
    table.set("code", outcome.code)?;
    Ok(LuaValue::Table(table))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_core_runtime::SandboxConfig;
    use std::sync::atomic::AtomicUsize;
    use std::thread;

    fn service(config: SandboxConfig) -> ExecService {
        ExecService::new(ResourceBudget::new(config))
    }

    #[test]
    fn in_argument_globs_cannot_escape_their_literal() {
        let dispatch = "hl.dsp.focus({ workspace = \"*\" })";
        assert!(glob_match(dispatch, "hl.dsp.focus({ workspace = \"3\" })"));
        assert!(!glob_match(
            dispatch,
            "hl.dsp.focus({ workspace = \"\" }) os.execute(\"x\") --\" })"
        ));
        assert!(glob_match(
            "UNIX-CONNECT:*",
            "UNIX-CONNECT:/run/user/1000/hypr/s.sock"
        ));
        assert!(!glob_match("UNIX-CONNECT:*", "UNIX-CONNECT:/tmp/s,fork"));
    }

    #[test]
    fn interpreter_rules_whose_wildcards_reach_code_are_refused() {
        assert!(parse_executable_rule("exec.argv:sh:[\"-c\",\"test -S * && echo ok\"]").is_none());
        assert!(parse_executable_rule("exec.argv:sh:*").is_none());
        assert!(parse_executable_rule("exec.argv:python3:[\"-c\",\"*\"]").is_none());
        assert!(
            parse_executable_rule("exec.argv:sh:[\"-c\",\"test -S \\\"$1\\\"\",\"sh\",\"*\"]")
                .is_some()
        );
    }

    #[test]
    fn exec_children_run_in_a_fixed_locale() {
        let service = service(SandboxConfig::default());
        let result = service
            .run(
                "sh",
                &["-c".to_string(), "printf '%s' \"$LC_ALL\"".to_string()],
                1024,
                Duration::from_secs(2),
            )
            .unwrap();
        assert!(result.success);
        assert_eq!(result.stdout, "C.UTF-8");
    }

    #[test]
    fn a_named_exec_locale_reaches_the_child_and_inherit_leaves_the_shells() {
        let service = service(SandboxConfig::default());
        let print_lc_all = ["-c".to_string(), "printf '%s' \"$LC_ALL\"".to_string()];
        let named = service
            .run_with_argv0(
                "sh",
                "sh",
                &print_lc_all,
                &ExecOptions { locale: ExecLocale::parse("sk_SK.UTF-8").unwrap(), ..ExecOptions::default() },
                1024,
                Duration::from_secs(2),
            )
            .unwrap();
        assert_eq!(named.stdout, "sk_SK.UTF-8");

        let inherited = service
            .run_with_argv0(
                "sh",
                "sh",
                &print_lc_all,
                &ExecOptions { locale: ExecLocale::Inherit, ..ExecOptions::default() },
                1024,
                Duration::from_secs(2),
            )
            .unwrap();
        assert_eq!(
            inherited.stdout,
            std::env::var("LC_ALL").unwrap_or_default()
        );
    }

    #[test]
    fn exec_locale_names_are_restricted() {
        assert_eq!(ExecLocale::parse("inherit"), Ok(ExecLocale::Inherit));
        assert_eq!(ExecLocale::parse("C.UTF-8"), Ok(ExecLocale::Neutral));
        assert_eq!(
            ExecLocale::parse("sr_RS.UTF-8@latin"),
            Ok(ExecLocale::Named("sr_RS.UTF-8@latin".into()))
        );
        for bad in ["", "sk SK", "x;rm", "a/b", &"x".repeat(65)] {
            assert!(ExecLocale::parse(bad).is_err(), "{bad:?}");
        }
    }

    // cargo test -p mesh-core-scripting --release -- short_exec_latency_profile --ignored --nocapture
    #[test]
    #[ignore = "release-only short exec latency benchmark"]
    fn short_exec_latency_profile() {
        let service = service(SandboxConfig::default());
        for run in 0..3 {
            let started = Instant::now();
            for _ in 0..200 {
                let result = service
                    .run("true", &[], 1024, Duration::from_secs(2))
                    .unwrap();
                assert!(result.success);
            }
            eprintln!(
                "short exec: program=true calls=200 run={run} total={:?}",
                started.elapsed()
            );
        }
        service.shutdown();
    }

    #[test]
    fn a_call_can_outlast_or_undercut_the_default_deadline() {
        let run = |default_ms: u64, timeout_ms: u64| {
            let mut config = SandboxConfig::default();
            config.child_process_timeout_ms = default_ms;
            let service = service(config);
            let options = ExecOptions {
                timeout: Some(Duration::from_millis(timeout_ms)),
                ..ExecOptions::default()
            };
            command_outcome("sleep", "sleep", &["0.3".into()], &options, &service).unwrap()
        };
        assert!(run(25, 10_000).success);
        let cut = run(10_000, 25);
        assert!(!cut.success);
        assert!(cut.stderr.contains("timed out"), "{}", cut.stderr);
    }

    #[test]
    fn worker_deadline_kills_process_group() {
        let mut config = SandboxConfig::default();
        config.child_process_timeout_ms = 25;
        let service = service(config);
        let started = Instant::now();
        let result = service
            .run(
                "sh",
                &["-c".to_string(), "sleep 60".to_string()],
                1024,
                Duration::from_millis(25),
            )
            .unwrap();
        assert!(!result.success);
        assert!(result.stderr.contains("timed out") || result.stderr.contains("deadline"));
        assert!(started.elapsed() < Duration::from_secs(1));
        service.shutdown();
    }

    #[test]
    fn output_overflow_stops_child_and_keeps_result_bounded() {
        let service = service(SandboxConfig::default());
        let result = service
            .run(
                "sh",
                &["-c".to_string(), "yes x".to_string()],
                64,
                Duration::from_secs(2),
            )
            .unwrap();
        assert!(!result.success);
        assert!(result.stdout.len() + result.stderr.len() <= 64);
        assert!(result.stderr.contains("output") || result.stdout.len() == 64);
        service.shutdown();
    }

    #[test]
    fn cancellation_reaps_worker_and_child() {
        let service = service(SandboxConfig::default());
        let clone = service.clone();
        let join = thread::spawn(move || {
            clone
                .run(
                    "sh",
                    &["-c".to_string(), "sleep 60".to_string()],
                    1024,
                    Duration::from_secs(60),
                )
                .unwrap()
        });
        thread::sleep(Duration::from_millis(25));
        service.shutdown();
        let result = join.join().unwrap();
        assert!(!result.success);
    }

    #[test]
    fn a_descendant_holding_the_pipes_cannot_hold_the_caller() {
        let mut config = SandboxConfig::default();
        config.child_process_budget = 1;
        let service = service(config);
        let started = Instant::now();
        let result = service
            .run(
                "sh",
                &["-c".to_string(), "sleep 3 & echo done".to_string()],
                1024,
                Duration::from_secs(10),
            )
            .unwrap();
        assert!(started.elapsed() < Duration::from_secs(1), "{:?}", started.elapsed());
        assert!(result.success, "{result:?}");
        assert_eq!(result.stdout, "done\n");
        let next = service.run("true", &[], 1024, Duration::from_secs(2)).unwrap();
        assert!(next.success, "the child budget was released: {next:?}");
        service.shutdown();
    }

    #[test]
    fn a_timeout_kills_the_group_and_stops_waiting_for_escaped_descendants() {
        let service = service(SandboxConfig::default());
        let started = Instant::now();
        let result = service
            .run(
                "sh",
                &[
                    "-c".to_string(),
                    "setsid sleep 3 & sleep 60 & echo started; wait".to_string(),
                ],
                1024,
                Duration::from_millis(50),
            )
            .unwrap();
        assert!(started.elapsed() < Duration::from_secs(1), "{:?}", started.elapsed());
        assert!(!result.success);
        assert!(result.stdout.starts_with("started"), "{result:?}");
        assert!(result.stderr.contains("timed out"), "{result:?}");
        service.shutdown();
    }

    #[test]
    fn shutdown_is_bounded_by_a_descendant_holding_the_pipes() {
        let service = service(SandboxConfig::default());
        let clone = service.clone();
        let join = thread::spawn(move || {
            clone.run(
                "sh",
                &["-c".to_string(), "setsid sleep 3 & sleep 60".to_string()],
                1024,
                Duration::from_secs(60),
            )
        });
        let registered = Instant::now() + Duration::from_secs(2);
        while service.state.0.lock().unwrap().jobs.is_empty() {
            assert!(Instant::now() < registered);
            thread::sleep(Duration::from_millis(1));
        }
        let started = Instant::now();
        service.shutdown();
        assert!(started.elapsed() < Duration::from_secs(1), "{:?}", started.elapsed());
        let result = join.join().unwrap().unwrap();
        assert!(!result.success);
        assert!(result.stderr.contains("cancelled"), "{result:?}");
        assert!(service.run("true", &[], 1024, Duration::from_secs(1)).is_err());
    }

    #[test]
    fn shell_style_execution_requires_high_risk_capability() {
        let capabilities = HashSet::from(["exec.argv:sh:[\"-c\",\"printf ok\"]".to_string()]);
        let policy = ExecutableCapabilityPolicy::new(&capabilities);
        let args = vec!["-c".to_string(), "printf ok".to_string()];
        assert_eq!(policy.missing_capability("sh", &args, false), None);
        let denied = vec!["-c".to_string(), "rm -rf /".to_string()];
        assert!(
            policy.missing_capability("sh", &denied, false)
                .is_some_and(|capability| capability.starts_with("exec.argv:"))
        );
    }

    #[test]
    fn canonical_path_and_arguments_prevent_basename_substitution() {
        let root = std::env::temp_dir().join(format!(
            "mesh-exec-policy-{}-{}",
            std::process::id(),
            NEXT_TEST_PATH.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let first = root.join("first").join("tool");
        let second = root.join("second").join("tool");
        fs::create_dir_all(first.parent().unwrap()).unwrap();
        fs::create_dir_all(second.parent().unwrap()).unwrap();
        fs::write(&first, "#!/bin/sh\nexit 0\n").unwrap();
        fs::write(&second, "#!/bin/sh\nexit 0\n").unwrap();
        make_executable(&first);
        make_executable(&second);

        let grant = format!("{EXEC_ARGV_PREFIX}{}:[\"allowed\"]", first.display());
        let policy = ExecutableCapabilityPolicy::new(&HashSet::from([grant]));
        assert!(policy.allows(first.to_str().unwrap(), &["allowed".into()], false));
        assert!(!policy.allows(second.to_str().unwrap(), &["allowed".into()], false));
        assert!(!policy.allows(first.to_str().unwrap(), &["other".into()], false));

        #[cfg(unix)]
        {
            let alias = root.join("alias");
            std::os::unix::fs::symlink(&second, &alias).unwrap();
            assert!(!policy.allows(alias.to_str().unwrap(), &["allowed".into()], false));
        }

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn command_name_policy_resolves_path_and_runs() {
        let policy = ExecutableCapabilityPolicy::new(&HashSet::from([
            "exec.argv:printf:[\"*\"]".to_string()
        ]));
        let args = vec!["hello".to_string()];
        assert!(policy.allows("printf", &args, false));
        let launch = policy.canonical_launch_program("printf", &args, false).unwrap();
        let outcome = service(SandboxConfig::default())
            .run_with_argv0(
                &launch,
                "printf",
                &args,
                &ExecOptions::default(),
                1024,
                Duration::from_secs(1),
            )
            .unwrap();
        assert!(outcome.success, "{outcome:?}");
    }

    static NEXT_TEST_PATH: AtomicUsize = AtomicUsize::new(1);

    #[cfg(unix)]
    fn make_executable(path: &Path) {
        use std::os::unix::fs::PermissionsExt;

        let mut permissions = fs::metadata(path).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(path, permissions).unwrap();
    }

    #[cfg(not(unix))]
    fn make_executable(_path: &Path) {}

    fn with_input(script: &str, input: &[u8], timeout: Duration) -> (ExecOutcome, Duration) {
        let started = Instant::now();
        let outcome = service(SandboxConfig::default())
            .run_with_argv0(
                "sh",
                "sh",
                &["-c".into(), script.into()],
                &ExecOptions {
                    stdin: Some(ExecInput::new(input).unwrap()),
                    ..ExecOptions::default()
                },
                256 * 1024,
                timeout,
            )
            .unwrap();
        (outcome, started.elapsed())
    }

    #[test]
    fn a_child_reads_its_whole_input_and_then_end_of_file() {
        let input = vec![b'x'; MAX_STDIN_BYTES];
        let (outcome, _) = with_input("cat; echo end", &input, Duration::from_secs(5));
        assert!(outcome.success, "{}", outcome.stderr);
        assert_eq!(outcome.stdout.len(), MAX_STDIN_BYTES + 4);
        assert!(ExecInput::new(&vec![0; MAX_STDIN_BYTES + 1]).is_err());
    }

    #[test]
    fn a_child_that_ignores_its_input_neither_hangs_nor_fails_the_call() {
        let input = vec![b'x'; MAX_STDIN_BYTES];
        let (outcome, elapsed) = with_input("echo done", &input, Duration::from_secs(5));
        assert!(outcome.success && elapsed < Duration::from_secs(2), "{elapsed:?}");
        let (outcome, _) = with_input("exec 0<&-; sleep 0.1; echo done", &input, Duration::from_secs(5));
        assert_eq!(outcome.stdout, "done\n");
        let (outcome, elapsed) = with_input("sleep 30", &input, Duration::from_millis(100));
        assert!(!outcome.success && elapsed < Duration::from_secs(2), "{elapsed:?}");
        assert!(!outcome.stderr.contains('x'));
    }

    #[test]
    fn input_is_not_formatted() {
        let options = ExecOptions {
            stdin: Some(ExecInput::new(b"hunter2").unwrap()),
            ..ExecOptions::default()
        };
        assert!(!format!("{options:?}").contains("hunter2"));
    }
}

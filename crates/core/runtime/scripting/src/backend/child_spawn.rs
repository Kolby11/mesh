//! Spawns `mesh.exec` and `mesh.exec_stream` children so they cannot outlive
//! the shell process, even when it is SIGKILLed or crashes, and without
//! stalling the shell's other threads.
//!
//! Linux delivers `PR_SET_PDEATHSIG` when the *thread* that created the child
//! exits, not when the process does. Backend Luau runs on Tokio workers that
//! `block_in_place` and the blocking pool retire, so arming the signal there
//! would kill healthy helpers. Every child is therefore created by one thread
//! that lives as long as the process, which makes the signal mean "the shell
//! died". Only the direct child is bound; its own descendants are not.
//!
//! Arming the signal needs code in the child, for which `std` forks. A fork
//! copies the shell's page tables while glibc holds every malloc arena, so
//! each helper stopped all allocating threads for 10-17 ms. The child here
//! shares the shell's memory until it executes, as `posix_spawn`'s does.

use std::ffi::{CString, OsStr, OsString};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::process::ExitStatusExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::Mutex;
use std::sync::mpsc::{self, Sender};

/// A helper to start with piped output, in the shell's working
/// directory and environment.
pub(super) struct HelperCommand<'a> {
    pub(super) program: &'a str,
    pub(super) argv0: &'a str,
    pub(super) args: &'a [String],
    /// One environment variable to set for the helper.
    pub(super) env: Option<(&'a str, &'a str)>,
    /// Pipe the helper's input instead of leaving it empty.
    pub(super) stdin: bool,
    /// Lead a new process group, so the helper's own children can be killed
    /// with it.
    pub(super) process_group: bool,
}

/// A running helper. Dropping one that was not waited for kills and reaps it.
#[derive(Debug)]
pub(super) struct Helper {
    pid: libc::pid_t,
    pidfd: OwnedFd,
    status: Option<ExitStatus>,
    process_group: bool,
}

/// The shell's ends of a helper's pipes.
pub(super) struct HelperOutput {
    /// The write end of its input, when that is piped.
    pub(super) stdin: Option<OwnedFd>,
    pub(super) stdout: OwnedFd,
    pub(super) stderr: OwnedFd,
}

impl HelperCommand<'_> {
    /// Spawn the helper with its lifetime bound to the shell process.
    pub(super) fn spawn(&self) -> io::Result<(Helper, HelperOutput)> {
        let image = Image::new(self)?;
        on_spawner_thread(move || image.spawn())
    }
}

impl Helper {
    /// Becomes readable when the helper exits.
    pub(super) fn exit_fd(&self) -> RawFd {
        self.pidfd.as_raw_fd()
    }

    pub(super) fn clone_exit_fd(&self) -> io::Result<OwnedFd> {
        self.pidfd.try_clone()
    }

    pub(super) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.reap(libc::WNOHANG)
    }

    pub(super) fn wait(&mut self) -> io::Result<ExitStatus> {
        loop {
            if let Some(status) = self.reap(0)? {
                return Ok(status);
            }
        }
    }

    /// Send a signal to the helper, and its process group if it leads one.
    pub(super) fn send_signal(&mut self, signal: libc::c_int) {
        // A reaped pid may already name another process.
        if self.status.is_none() {
            let target = if self.process_group { -self.pid } else { self.pid };
            // SAFETY: kill takes no pointers, and the unreaped child still
            // owns its pid.
            unsafe { libc::kill(target, signal) };
        }
    }

    /// SIGKILL the helper, and its process group if it leads one.
    pub(super) fn kill(&mut self) {
        self.send_signal(libc::SIGKILL);
    }

    fn reap(&mut self, flags: libc::c_int) -> io::Result<Option<ExitStatus>> {
        if self.status.is_some() {
            return Ok(self.status);
        }
        let mut status = 0;
        loop {
            // SAFETY: `status` is writable for the call.
            match unsafe { libc::waitpid(self.pid, &mut status, flags) } {
                -1 => {
                    let error = io::Error::last_os_error();
                    if error.kind() != io::ErrorKind::Interrupted {
                        return Err(error);
                    }
                }
                0 => return Ok(None),
                _ => {
                    self.status = Some(ExitStatus::from_raw(status));
                    return Ok(self.status);
                }
            }
        }
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        if self.status.is_none() {
            self.kill();
            let _ = self.wait();
        }
    }
}

/// Everything the child needs, allocated before it exists: it runs in the
/// shell's memory and must not allocate.
struct Image {
    program: CString,
    argv: CStringArray,
    /// `argv` for a program without an interpreter line, which `execvp` runs
    /// through the shell.
    script_argv: CStringArray,
    envp: CStringArray,
    stdin: bool,
    process_group: bool,
}

struct CStringArray {
    _strings: Vec<CString>,
    pointers: Vec<*const libc::c_char>,
}

// SAFETY: the pointers refer to the heap buffers of the strings beside them,
// which are never modified.
unsafe impl Send for CStringArray {}

impl CStringArray {
    fn new(strings: Vec<CString>) -> Self {
        let pointers = strings
            .iter()
            .map(|string| string.as_ptr())
            .chain([std::ptr::null()])
            .collect();
        Self {
            _strings: strings,
            pointers,
        }
    }
}

const SCRIPT_SHELL: &std::ffi::CStr = c"/bin/sh";
/// Ample for the child's few calls: signals stay blocked while it uses it.
const CHILD_STACK_BYTES: usize = 64 * 1024;

struct ChildStart<'a> {
    image: &'a Image,
    stdin: RawFd,
    stdout: RawFd,
    stderr: RawFd,
    shell: libc::pid_t,
    /// Why the helper did not start; written by the child.
    error: libc::c_int,
}

impl Image {
    fn new(command: &HelperCommand<'_>) -> io::Result<Self> {
        let program = c_string(resolve_program(command.program)?.as_os_str())?;
        let args = command
            .args
            .iter()
            .map(|arg| c_string(OsStr::new(arg)))
            .collect::<io::Result<Vec<_>>>()?;
        let mut argv = vec![c_string(OsStr::new(command.argv0))?];
        argv.extend(args.iter().cloned());
        let mut script_argv = vec![SCRIPT_SHELL.to_owned(), program.clone()];
        script_argv.extend(args);
        let mut envp = Vec::new();
        for (name, value) in std::env::vars_os() {
            if command.env.is_none_or(|(replaced, _)| name != replaced) {
                envp.push(environment_entry(&name, &value)?);
            }
        }
        if let Some((name, value)) = command.env {
            envp.push(environment_entry(OsStr::new(name), OsStr::new(value))?);
        }
        Ok(Self {
            program,
            argv: CStringArray::new(argv),
            script_argv: CStringArray::new(script_argv),
            envp: CStringArray::new(envp),
            stdin: command.stdin,
            process_group: command.process_group,
        })
    }

    fn spawn(&self) -> io::Result<(Helper, HelperOutput)> {
        let (child_stdin, stdin) = if self.stdin {
            let (read, write) = pipe()?;
            (read, Some(write))
        } else {
            (std::fs::File::open("/dev/null")?.into(), None)
        };
        let (stdout, child_stdout) = pipe()?;
        let (stderr, child_stderr) = pipe()?;
        let mut start = ChildStart {
            image: self,
            stdin: child_stdin.as_raw_fd(),
            stdout: child_stdout.as_raw_fd(),
            stderr: child_stderr.as_raw_fd(),
            shell: std::process::id() as libc::pid_t,
            error: 0,
        };
        let mut stack = vec![0_u128; CHILD_STACK_BYTES / size_of::<u128>()];
        let mut pidfd: RawFd = -1;
        // SAFETY: CLONE_VFORK suspends this thread until the child executes or
        // exits, so `start`, `stack` and `pidfd` outlive its use of them.
        // `run_child` neither allocates nor unwinds. Signals are blocked in
        // both, so no handler runs in the child on the shared memory.
        let (pid, clone_error) = unsafe {
            let mut all = std::mem::zeroed();
            let mut previous = std::mem::zeroed();
            libc::sigfillset(&mut all);
            libc::pthread_sigmask(libc::SIG_SETMASK, &all, &mut previous);
            let pid = libc::clone(
                run_child,
                stack.as_mut_ptr_range().end.cast(),
                libc::CLONE_VM | libc::CLONE_VFORK | libc::CLONE_PIDFD | libc::SIGCHLD,
                (&raw mut start).cast(),
                &raw mut pidfd,
            );
            let error = io::Error::last_os_error();
            libc::pthread_sigmask(libc::SIG_SETMASK, &previous, std::ptr::null_mut());
            (pid, error)
        };
        if pid == -1 {
            return Err(clone_error);
        }
        let mut helper = Helper {
            pid,
            // SAFETY: a successful CLONE_PIDFD stored a new descriptor.
            pidfd: unsafe { OwnedFd::from_raw_fd(pidfd) },
            status: None,
            process_group: self.process_group,
        };
        // SAFETY: the child wrote it, if at all, before this thread resumed.
        let error = unsafe { (&raw const start.error).read_volatile() };
        if error != 0 {
            let _ = helper.wait();
            return Err(io::Error::from_raw_os_error(error));
        }
        Ok((helper, HelperOutput { stdin, stdout, stderr }))
    }
}

/// The child between clone and exec. It shares the shell's memory, so it only
/// makes async-signal-safe calls and writes nothing but `error`.
extern "C" fn run_child(start: *mut libc::c_void) -> libc::c_int {
    let start = start.cast::<ChildStart<'_>>();
    // SAFETY: `start` is valid while the parent is suspended, and every
    // pointer in it was prepared by `Image::new`.
    unsafe {
        prepare_and_execute(&*start);
        (&raw mut (*start).error).write_volatile(*libc::__errno_location());
        libc::_exit(127)
    }
}

/// Returns only on failure, with `errno` set.
unsafe fn prepare_and_execute(start: &ChildStart<'_>) {
    unsafe {
        // Handlers are code of the shell. Its signal table was copied, so this
        // does not change the shell's own.
        for signal in 1..=libc::SIGRTMAX() {
            let mut action: libc::sigaction = std::mem::zeroed();
            if libc::sigaction(signal, std::ptr::null(), &mut action) == 0
                && (signal == libc::SIGPIPE || action.sa_sigaction != libc::SIG_IGN)
                && action.sa_sigaction != libc::SIG_DFL
            {
                action.sa_sigaction = libc::SIG_DFL;
                action.sa_flags = 0;
                libc::sigaction(signal, &action, std::ptr::null_mut());
            }
        }
        if start.image.process_group && libc::setpgid(0, 0) == -1 {
            return;
        }
        if libc::prctl(
            libc::PR_SET_PDEATHSIG,
            libc::SIGKILL as libc::c_ulong,
            0,
            0,
            0,
        ) == -1
        {
            return;
        }
        // A shell that died before the prctl would never send the signal; the
        // child has already been reparented.
        if libc::getppid() != start.shell {
            *libc::__errno_location() = libc::ESRCH;
            return;
        }
        for (from, to) in [(start.stdin, 0), (start.stdout, 1), (start.stderr, 2)] {
            if libc::dup2(from, to) == -1 {
                return;
            }
        }
        let mut none = std::mem::zeroed();
        libc::sigemptyset(&mut none);
        libc::pthread_sigmask(libc::SIG_SETMASK, &none, std::ptr::null_mut());
        let image = start.image;
        let envp = image.envp.pointers.as_ptr();
        libc::execve(image.program.as_ptr(), image.argv.pointers.as_ptr(), envp);
        if *libc::__errno_location() == libc::ENOEXEC {
            libc::execve(SCRIPT_SHELL.as_ptr(), image.script_argv.pointers.as_ptr(), envp);
        }
    }
}

/// A close-on-exec pipe as (read end, write end). Neither is a standard
/// descriptor, which Rust's runtime keeps open, so installing one in the child
/// cannot replace another.
fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [-1; 2];
    // SAFETY: `fds` holds two descriptors; both are owned by nothing else.
    unsafe {
        if libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok((OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])))
    }
}

/// The file `execvp` would run for `program`.
fn resolve_program(program: &str) -> io::Result<PathBuf> {
    if program.contains('/') {
        return Ok(program.into());
    }
    std::env::var_os("PATH")
        .iter()
        .flat_map(std::env::split_paths)
        .map(|directory| directory.join(program))
        .find(|path| is_executable_file(path))
        .ok_or_else(|| io::Error::from_raw_os_error(libc::ENOENT))
}

fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

fn environment_entry(name: &OsStr, value: &OsStr) -> io::Result<CString> {
    let mut entry = OsString::with_capacity(name.len() + value.len() + 1);
    entry.push(name);
    entry.push("=");
    entry.push(value);
    CString::new(entry.into_vec()).map_err(io::Error::from)
}

fn c_string(value: &OsStr) -> io::Result<CString> {
    CString::new(value.as_bytes()).map_err(io::Error::from)
}

type Job = Box<dyn FnOnce() + Send>;

static SPAWNER: Mutex<Option<Sender<Job>>> = Mutex::new(None);

fn on_spawner_thread<T: Send + 'static>(
    job: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    let (reply, result) = mpsc::sync_channel(1);
    spawner()?
        .send(Box::new(move || {
            let _ = reply.send(job());
        }))
        .map_err(|_| io::Error::other("helper spawner thread is gone"))?;
    result
        .recv()
        .map_err(|_| io::Error::other("helper spawn panicked"))?
}

fn spawner() -> io::Result<Sender<Job>> {
    let mut slot = SPAWNER.lock().unwrap_or_else(|poison| poison.into_inner());
    if let Some(sender) = slot.as_ref() {
        return Ok(sender.clone());
    }
    let (sender, jobs) = mpsc::channel::<Job>();
    std::thread::Builder::new()
        .name("mesh-helper-spawn".into())
        .spawn(move || {
            // The static keeps a sender alive, so this loop never ends. A
            // panicking job must not end it either: the thread's exit would
            // signal every child it ever created.
            while let Ok(job) = jobs.recv() {
                let _ = catch_unwind(AssertUnwindSafe(job));
            }
        })?;
    *slot = Some(sender.clone());
    Ok(sender)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn run(program: &str, args: &[&str], env: Option<(&str, &str)>) -> (ExitStatus, String, String) {
        let args = args.iter().map(ToString::to_string).collect::<Vec<_>>();
        let (mut helper, output) = HelperCommand {
            program,
            argv0: "given-name",
            args: &args,
            env,
            stdin: false,
            process_group: true,
        }
        .spawn()
        .unwrap();
        let (mut stdout, mut stderr) = (String::new(), String::new());
        std::fs::File::from(output.stdout).read_to_string(&mut stdout).unwrap();
        std::fs::File::from(output.stderr).read_to_string(&mut stderr).unwrap();
        (helper.wait().unwrap(), stdout, stderr)
    }

    #[test]
    fn a_helper_gets_its_name_arguments_environment_and_streams() {
        let script = "echo \"$0|$1|$MESH_SPAWN_TEST|$(cat)|$(cut -d' ' -f5 /proc/$$/stat)|$$\"; echo problem >&2; exit 3";
        let (status, stdout, stderr) =
            run("sh", &["-c", script, "zero", "a b"], Some(("MESH_SPAWN_TEST", "set")));
        assert_eq!(status.code(), Some(3));
        assert_eq!(stderr, "problem\n");
        let fields = stdout.trim().split('|').collect::<Vec<_>>();
        assert_eq!(fields[..4], ["zero", "a b", "set", ""]);
        assert_eq!(fields[4], fields[5], "the helper leads its own process group");
    }

    #[test]
    fn a_helper_starts_with_default_signals() {
        let (_, stdout, _) = run("sh", &["-c", "grep -E '^Sig(Blk|Ign)' /proc/self/status"], None);
        let masks = stdout
            .lines()
            .map(|line| u64::from_str_radix(line.split_whitespace().nth(1).unwrap(), 16).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(masks[0], 0, "nothing is blocked: {stdout}");
        assert_eq!(masks[1] & (1 << (libc::SIGPIPE - 1)), 0, "SIGPIPE is not ignored");
    }

    #[test]
    fn a_program_that_cannot_start_reports_why() {
        let missing = |program| {
            HelperCommand { program, argv0: program, args: &[], env: None, stdin: false, process_group: false }
                .spawn()
                .map(drop)
                .unwrap_err()
        };
        assert_eq!(missing("mesh-no-such-helper").kind(), io::ErrorKind::NotFound);
        assert_eq!(missing("/no/such/helper").kind(), io::ErrorKind::NotFound);
        assert_eq!(missing("/dev/null").kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn a_script_without_an_interpreter_line_runs_in_the_shell() {
        use std::os::unix::fs::PermissionsExt;
        let script = std::env::temp_dir().join(format!("mesh-helper-{}", std::process::id()));
        std::fs::write(&script, "echo \"script $1\"\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (status, stdout, _) = run(script.to_str().unwrap(), &["ran"], None);
        std::fs::remove_file(&script).unwrap();
        assert!(status.success());
        assert_eq!(stdout, "script ran\n");
    }

    #[test]
    fn dropping_a_helper_kills_and_reaps_it() {
        let args = ["60".to_owned()];
        let (helper, _output) =
            HelperCommand { program: "sleep", argv0: "sleep", args: &args, env: None, stdin: false, process_group: false }
                .spawn()
                .unwrap();
        let pid = helper.pid;
        drop(helper);
        assert!(!Path::new(&format!("/proc/{pid}")).exists());
    }

    /// Prints what starting a helper costs a thread that keeps allocating.
    #[test]
    #[ignore = "release-only helper start cost with a large heap"]
    fn helper_start_stall_profile() {
        let mut heap = (0..200 << 8).map(|i| vec![i as u8; 4096]).collect::<Vec<_>>();
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let finished = done.clone();
        let starts = std::thread::spawn(move || {
            let mut times = (0..100)
                .map(|_| {
                    let started = std::time::Instant::now();
                    let forked = std::env::var_os("MESH_PROFILE_FORK").is_some();
                    if forked {
                        use std::os::unix::process::CommandExt;
                        let mut command = std::process::Command::new("true");
                        // SAFETY: an empty hook, which only rules out posix_spawn.
                        unsafe { command.pre_exec(|| Ok(())) };
                        let mut child = command.spawn().unwrap();
                        let time = started.elapsed();
                        child.wait().unwrap();
                        return time;
                    }
                    let (mut helper, _output) = HelperCommand {
                        program: "true", argv0: "true", args: &[], env: None, stdin: false, process_group: true,
                    }
                    .spawn()
                    .unwrap();
                    let time = started.elapsed();
                    helper.wait().unwrap();
                    time
                })
                .collect::<Vec<_>>();
            finished.store(true, std::sync::atomic::Ordering::Release);
            times.sort();
            times
        });
        let mut stalls = Vec::new();
        let mut index = 0;
        while !done.load(std::sync::atomic::Ordering::Acquire) {
            let started = std::time::Instant::now();
            index = (index + 7919) % heap.len();
            heap[index] = vec![index as u8; 4096];
            stalls.push(started.elapsed());
        }
        stalls.sort();
        let times = starts.join().unwrap();
        eprintln!(
            "start p50 {:?} max {:?}; allocating thread: 100 worst stalls sum {:?}, max {:?}",
            times[50],
            times[99],
            stalls.iter().rev().take(100).sum::<std::time::Duration>(),
            stalls.last().unwrap(),
        );
    }
}

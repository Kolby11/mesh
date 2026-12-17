//! Spawns `mesh.exec` and `mesh.exec_stream` children so they cannot outlive
//! the shell process, even when it is SIGKILLed or crashes.
//!
//! Linux delivers `PR_SET_PDEATHSIG` when the *thread* that forked the child
//! exits, not when the process does. Backend Luau runs on Tokio workers that
//! `block_in_place` and the blocking pool retire, so arming the signal there
//! would kill healthy helpers. Every child is therefore forked from one thread
//! that lives as long as the process, which makes the signal mean "the shell
//! died". Only the direct child is bound; its own descendants are not.

use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::process::{Child, Command};
use std::sync::Mutex;
use std::sync::mpsc::{self, Sender};

type Job = Box<dyn FnOnce() + Send>;

static SPAWNER: Mutex<Option<Sender<Job>>> = Mutex::new(None);

/// Spawn `command` with its lifetime bound to the shell process.
pub(super) fn spawn_std(mut command: Command) -> io::Result<Child> {
    bind_to_shell_lifetime(&mut command);
    on_spawner_thread(move || command.spawn())
}

/// Spawn `command` with its lifetime bound to the shell process, registering
/// the child with `runtime`'s process driver.
pub(super) fn spawn_tokio(
    mut command: tokio::process::Command,
    runtime: tokio::runtime::Handle,
) -> io::Result<tokio::process::Child> {
    bind_to_shell_lifetime(command.as_std_mut());
    on_spawner_thread(move || {
        let _runtime = runtime.enter();
        command.spawn()
    })
}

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
            // signal every child it ever forked.
            while let Ok(job) = jobs.recv() {
                let _ = catch_unwind(AssertUnwindSafe(job));
            }
        })?;
    *slot = Some(sender.clone());
    Ok(sender)
}

#[cfg(target_os = "linux")]
fn bind_to_shell_lifetime(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    let shell = std::process::id() as libc::pid_t;
    // SAFETY: the hook only makes async-signal-safe syscalls and does not
    // allocate.
    unsafe {
        command.pre_exec(move || {
            if libc::prctl(
                libc::PR_SET_PDEATHSIG,
                libc::SIGKILL as libc::c_ulong,
                0,
                0,
                0,
            ) == -1
            {
                return Err(io::Error::last_os_error());
            }
            // A shell that died between fork and prctl would never send the
            // signal; the child has already been reparented.
            if libc::getppid() != shell {
                return Err(io::Error::from_raw_os_error(libc::ESRCH));
            }
            Ok(())
        });
    }
}

#[cfg(not(target_os = "linux"))]
fn bind_to_shell_lifetime(_command: &mut Command) {}

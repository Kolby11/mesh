//! Name-scoped process discovery and exit watches for backend providers.

use super::exec_stream::{StreamEvent, StreamEventKind, StreamHandle, StreamState};
use super::host_sources::{finish, spawn_source};
use std::io;
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::Arc;
use tokio::io::unix::AsyncFd;

const MAX_MATCHES: usize = 1024;
const MAX_ENTRIES: usize = 65536;

fn matches(directory: &Path, program: &str) -> bool {
    // SAFETY: geteuid has no arguments or preconditions.
    let uid = unsafe { libc::geteuid() };
    directory.metadata().is_ok_and(|meta| meta.uid() == uid)
        && std::fs::read_link(directory.join("exe"))
            .is_ok_and(|exe| exe.file_name() == Some(program.as_ref()))
}

pub(super) fn snapshot(program: &str) -> Result<serde_json::Value, String> {
    let mut pids = Vec::new();
    let mut truncated = false;
    for (index, entry) in std::fs::read_dir("/proc")
        .map_err(|error| error.to_string())?
        .enumerate()
    {
        if index >= MAX_ENTRIES {
            truncated = true;
            break;
        }
        let Ok(entry) = entry else { continue };
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<i32>() else {
            continue;
        };
        if matches(&entry.path(), program) {
            if pids.len() == MAX_MATCHES {
                truncated = true;
                break;
            }
            pids.push(pid);
        }
    }
    pids.sort_unstable();
    Ok(serde_json::json!({ "pids": pids, "truncated": truncated }))
}

fn open(program: &str, pid: i32) -> io::Result<Option<OwnedFd>> {
    if pid <= 0 {
        return Ok(None);
    }
    // SAFETY: pidfd_open takes a pid and flags and returns a fresh descriptor.
    let raw = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) } as i32;
    if raw < 0 {
        let error = io::Error::last_os_error();
        return match error.raw_os_error() {
            Some(libc::ESRCH | libc::EPERM | libc::EINVAL) => Ok(None),
            _ => Err(error),
        };
    }
    // SAFETY: raw is the owned descriptor returned by pidfd_open above.
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    if !matches(Path::new(&format!("/proc/{pid}")), program) {
        return Ok(None);
    }
    // A recycled PID could have matched a different process after pidfd_open.
    // The original pidfd is already readable in that case.
    let mut poll = libc::pollfd {
        fd: raw,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: poll is one valid pollfd, and fd remains open for this call.
    match unsafe { libc::poll(&mut poll, 1, 0) } {
        0 => Ok(Some(fd)),
        -1 => Err(io::Error::last_os_error()),
        _ => Ok(None),
    }
}

pub(super) fn watch(
    state: &Arc<StreamState>,
    program: &str,
    pid: i32,
) -> io::Result<Option<StreamHandle>> {
    let Some(fd) = open(program, pid)? else {
        return Ok(None);
    };
    spawn_source(
        state,
        format!("process:{program}"),
        &pid.to_string(),
        move |state, stream, mut stop| async move {
            let result = async {
                let fd = AsyncFd::new(fd)?;
                state.push_event(StreamEvent {
                    stream: stream.clone(),
                    kind: StreamEventKind::Started,
                });
                tokio::select! {
                    biased;
                    _ = &mut stop => {},
                    ready = fd.readable() => {
                        let _ready = ready?;
                        state.push_event(StreamEvent {
                            stream: stream.clone(),
                            kind: StreamEventKind::Line("exited".into()),
                        });
                    }
                }
                Ok::<_, io::Error>(())
            }
            .await;
            finish(&state, stream, result.err().map(|error| error.to_string()));
        },
    )
    .map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn process_observation_matches_exact_executable_names_only() {
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().to_str().unwrap();
        let result = snapshot(name).unwrap();
        let pid = std::process::id();
        assert!(
            result["pids"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry == pid)
        );
        assert!(open("different-executable", pid as i32).unwrap().is_none());
        assert!(open(name, -1).unwrap().is_none());
    }

    #[tokio::test]
    async fn process_watch_reports_real_exit_and_shutdown_does_not_signal_the_target() {
        let state = StreamState::new();
        let mut child = std::process::Command::new("sleep")
            .arg("3")
            .spawn()
            .unwrap();
        let pid = child.id() as i32;
        let name = std::fs::read_link(format!("/proc/{pid}/exe")).unwrap();
        let name = name.file_name().unwrap().to_str().unwrap();
        let first = watch(&state, name, pid).unwrap().unwrap();
        assert!(state.request_stop(first.id()));
        let second = watch(&state, name, pid).unwrap().unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                state.wait_for_event().await;
                let events = state.drain_events();
                assert!(
                    !events
                        .iter()
                        .any(|event| matches!(event.kind, StreamEventKind::Line(_)))
                );
                if events.iter().any(|event| {
                    event.stream.id() == first.id()
                        && matches!(event.kind, StreamEventKind::Exited(_))
                }) {
                    break;
                }
            }
        })
        .await
        .unwrap();
        assert!(child.try_wait().unwrap().is_none());
        child.kill().unwrap();
        child.wait().unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                state.wait_for_event().await;
                let events = state.drain_events();
                if events.iter().any(|event| {
                    event.stream.id() == second.id()
                        && matches!(&event.kind, StreamEventKind::Line(line) if line == "exited")
                }) {
                    break;
                }
            }
        })
        .await
        .unwrap();
    }
}

use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) fn output(
    command: &mut Command,
    cancelled: Option<&AtomicBool>,
    stdout_limit: usize,
) -> io::Result<Output> {
    let Some(cancelled) = cancelled else {
        return command.output();
    };
    if cancelled.load(Ordering::Acquire) {
        return Err(io::Error::other("package operation cancelled"));
    }
    let mut child = command
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let result = collect(&mut child, cancelled, stdout_limit);
    if let Err(error) = &result
        && error.raw_os_error() != Some(libc::ECHILD)
    {
        // Git helpers can still hold pipes or write into the transaction. The
        // unreaped leader reserves the process group ID until we signal it.
        // SAFETY: process_group(0) made this child its own group leader.
        unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) };
        let _ = child.wait();
    }
    result
}

fn collect(child: &mut Child, cancelled: &AtomicBool, stdout_limit: usize) -> io::Result<Output> {
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let mut pipes = [stdout.as_raw_fd(), stderr.as_raw_fd()].map(|fd| libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    });
    let streams: [&mut dyn Read; 2] = [&mut stdout, &mut stderr];
    let mut buffers = [Vec::new(), Vec::new()];
    let mut chunk = [0; 16384];
    loop {
        if cancelled.load(Ordering::Acquire) {
            return Err(io::Error::other("package operation cancelled"));
        }
        if pipes.iter().all(|pipe| pipe.fd < 0)
            && let Some(status) = child.try_wait()?
        {
            let [stdout, stderr] = buffers;
            return Ok(Output {
                status,
                stdout,
                stderr,
            });
        }
        // SAFETY: both entries remain valid for poll, which ignores negative fds.
        if unsafe { libc::poll(pipes.as_mut_ptr(), pipes.len() as libc::nfds_t, 20) } < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
        for (i, pipe) in pipes.iter_mut().enumerate() {
            if pipe.revents == 0 {
                continue;
            }
            let n = match streams[i].read(&mut chunk) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => result?,
            };
            if n == 0 {
                pipe.fd = -1;
                continue;
            }
            if i == 0 && buffers[i].len() + n > stdout_limit {
                return Err(io::Error::other(
                    "package fetch output exceeded its size limit",
                ));
            }
            // Drain the entire diagnostics stream even after the retained prefix.
            let keep = if i == 1 {
                n.min(65536 - buffers[i].len())
            } else {
                n
            };
            buffers[i].extend_from_slice(&chunk[..keep]);
        }
    }
}

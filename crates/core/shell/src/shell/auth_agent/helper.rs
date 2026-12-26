//! polkit's authentication helper: the program that talks to PAM as root and
//! reports the outcome to polkitd.
//!
//! The core never checks a password itself. It relays prompts and answers
//! over a line protocol: the first line written is polkit's cookie, then one
//! line per answered prompt; the helper writes `PAM_PROMPT_ECHO_OFF`,
//! `PAM_PROMPT_ECHO_ON`, `PAM_ERROR_MSG` or `PAM_TEXT_INFO` with an escaped
//! text, and ends with `SUCCESS` or `FAILURE`. polkit 127 and later serves the
//! helper on a socket; earlier versions install it setuid root. The cookie
//! never appears in an argument list, where other users could read it.

use mesh_core_frontend_shell_adapter::SessionSecret;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};

const HELPER_SOCKET: &str = "/run/polkit/agent-helper.socket";
/// Where NixOS, Fedora and Arch, openSUSE, and older Debian install it.
const HELPER_PATHS: [&str; 4] = [
    "/run/wrappers/bin/polkit-agent-helper-1",
    "/usr/lib/polkit-1/polkit-agent-helper-1",
    "/usr/libexec/polkit-1/polkit-agent-helper-1",
    "/usr/lib/policykit-1/polkit-agent-helper-1",
];
/// Longer lines than polkit's own messages; more is a broken helper.
const MAX_LINE_BYTES: u64 = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum HelperEvent {
    Prompt { echo: bool, text: String },
    Info(String),
    Error(String),
    Finished(HelperOutcome),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum HelperOutcome {
    /// The helper told polkitd that the user authenticated.
    Success,
    /// PAM refused.
    Failure,
    /// The helper could not run or stopped without a verdict.
    Broken(String),
}

/// A running helper's two ends.
pub(super) struct HelperProcess {
    pub(super) reader: Box<dyn Read + Send>,
    pub(super) writer: Box<dyn Write + Send>,
    pub(super) control: HelperControl,
}

pub(super) enum HelperControl {
    Child(Child),
    Socket(UnixStream),
}

impl HelperControl {
    /// Ask the helper to end; its worker then sees end of file.
    fn stop(&self) {
        match self {
            Self::Child(child) => {
                if let Ok(pid) = libc::pid_t::try_from(child.id()) {
                    // SAFETY: `child` is not reaped while this handle exists,
                    // so the pid still names it.
                    unsafe { libc::kill(pid, libc::SIGTERM) };
                }
            }
            Self::Socket(stream) => {
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
        }
    }
}

pub(super) trait HelperLauncher: Send + Sync {
    /// `Err` with a user-facing reason when no helper can be started.
    fn availability(&self) -> Result<(), String>;
    /// Start the helper for `user` and hand it `cookie`. Runs on a worker
    /// thread.
    fn launch(&self, user: &str, cookie: &SessionSecret) -> io::Result<HelperProcess>;
}

pub(super) struct PolkitHelper;

impl HelperLauncher for PolkitHelper {
    fn availability(&self) -> Result<(), String> {
        if trusted_socket(Path::new(HELPER_SOCKET)) || installed_helper().is_some() {
            return Ok(());
        }
        Err("polkit's authentication helper (polkit-agent-helper-1) is not installed".into())
    }

    fn launch(&self, user: &str, cookie: &SessionSecret) -> io::Result<HelperProcess> {
        // The user name is one line of the socket protocol.
        if user.is_empty() || user.contains(['\n', '\0']) {
            return Err(io::Error::other(
                "the user to authenticate has no usable name",
            ));
        }
        if trusted_socket(Path::new(HELPER_SOCKET))
            && let Ok(process) = connect_helper(Path::new(HELPER_SOCKET), user, cookie)
        {
            return Ok(process);
        }
        let path = installed_helper()
            .ok_or_else(|| io::Error::other("no trusted polkit-agent-helper-1 is installed"))?;
        let mut command = Command::new(path);
        command.arg(user).env_clear().current_dir("/");
        spawn_helper(command, cookie)
    }
}

fn installed_helper() -> Option<PathBuf> {
    HELPER_PATHS
        .iter()
        .map(PathBuf::from)
        .find(|path| trusted_helper(path))
}

/// Whether only root can have put this setuid program here: it, every
/// directory above it and every link on the way belong to root and nobody
/// else may write them.
pub(super) fn trusted_helper(path: &Path) -> bool {
    let Ok(resolved) = path.canonicalize() else {
        return false;
    };
    let setuid = std::fs::metadata(&resolved)
        .is_ok_and(|metadata| metadata.is_file() && metadata.mode() & libc::S_ISUID != 0);
    setuid && only_root_writes(path) && only_root_writes(&resolved)
}

fn trusted_socket(path: &Path) -> bool {
    use std::os::unix::fs::FileTypeExt;
    std::fs::symlink_metadata(path)
        .is_ok_and(|metadata| metadata.file_type().is_socket() && metadata.uid() == 0)
        && path.parent().is_some_and(only_root_writes)
}

fn only_root_writes(path: &Path) -> bool {
    path.ancestors().all(|component| {
        std::fs::symlink_metadata(component).is_ok_and(|metadata| {
            // A link's own mode is always 0777; its directory guards it.
            metadata.uid() == 0
                && (metadata.file_type().is_symlink() || metadata.mode() & 0o022 == 0)
        })
    })
}

/// Start `command` as a helper: the cookie goes to its standard input.
pub(super) fn spawn_helper(
    mut command: Command,
    cookie: &SessionSecret,
) -> io::Result<HelperProcess> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let (Some(mut writer), Some(reader)) = (child.stdin.take(), child.stdout.take()) else {
        return Err(io::Error::other("the helper has no pipes"));
    };
    if let Err(error) = write_line(&mut writer, cookie) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    Ok(HelperProcess {
        reader: Box::new(reader),
        writer: Box::new(writer),
        control: HelperControl::Child(child),
    })
}

/// Connect to polkit's socket-activated helper. The peer must be root.
fn connect_helper(path: &Path, user: &str, cookie: &SessionSecret) -> io::Result<HelperProcess> {
    let mut writer = UnixStream::connect(path)?;
    if peer_uid(&writer)? != 0 {
        return Err(io::Error::other("the helper socket is not served by root"));
    }
    write_line(&mut writer, &SessionSecret::new(user))?;
    write_line(&mut writer, cookie)?;
    Ok(HelperProcess {
        reader: Box::new(writer.try_clone()?),
        control: HelperControl::Socket(writer.try_clone()?),
        writer: Box::new(writer),
    })
}

fn peer_uid(stream: &UnixStream) -> io::Result<libc::uid_t> {
    let mut credentials = libc::ucred {
        pid: 0,
        uid: libc::uid_t::MAX,
        gid: libc::gid_t::MAX,
    };
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: the pointers describe one live `ucred` and its exact size.
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            std::ptr::from_mut(&mut credentials).cast(),
            &raw mut length,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(credentials.uid)
}

/// Write `line` and its newline in one piece from a buffer that is wiped.
fn write_line(writer: &mut dyn Write, line: &SessionSecret) -> io::Result<()> {
    if line.as_bytes().contains(&b'\n') {
        return Err(io::Error::other("a protocol line cannot hold a newline"));
    }
    let mut framed = Vec::with_capacity(line.as_bytes().len() + 1);
    framed.extend_from_slice(line.as_bytes());
    framed.push(b'\n');
    let framed = SessionSecret::from_bytes(framed);
    writer.write_all(framed.as_bytes())?;
    writer.flush()
}

#[derive(Default)]
struct Shared {
    writer: Option<Box<dyn Write + Send>>,
    control: Option<HelperControl>,
    stopped: bool,
}

/// One conversation with the helper, read by a worker thread. Dropping it
/// ends the helper.
pub(super) struct HelperSession {
    events: Receiver<HelperEvent>,
    shared: Arc<Mutex<Shared>>,
}

impl HelperSession {
    pub(super) fn start(
        launcher: Arc<dyn HelperLauncher>,
        user: String,
        cookie: SessionSecret,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> io::Result<Self> {
        let (sender, events) = mpsc::channel();
        let shared = Arc::new(Mutex::new(Shared::default()));
        let worker = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("mesh-auth-helper".into())
            .spawn(move || {
                let report = |event| {
                    let _ = sender.send(event);
                    wake();
                };
                let launched = launcher.launch(&user, &cookie);
                drop(cookie);
                let outcome = match launched {
                    Ok(process) => converse(process, &worker, &report),
                    Err(error) => HelperOutcome::Broken(error.to_string()),
                };
                report(HelperEvent::Finished(outcome));
            })?;
        Ok(Self { events, shared })
    }

    pub(super) fn next_event(&self) -> Option<HelperEvent> {
        match self.events.try_recv() {
            Ok(event) => Some(event),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(HelperEvent::Finished(HelperOutcome::Broken(
                "the helper's reader stopped".into(),
            ))),
        }
    }

    pub(super) fn respond(&self, answer: &SessionSecret) -> io::Result<()> {
        let mut shared = lock(&self.shared);
        let writer = shared
            .writer
            .as_mut()
            .ok_or_else(|| io::Error::other("the helper has already ended"))?;
        write_line(writer, answer)
    }
}

impl Drop for HelperSession {
    fn drop(&mut self) {
        let mut shared = lock(&self.shared);
        shared.stopped = true;
        shared.writer = None;
        if let Some(control) = &shared.control {
            control.stop();
        }
    }
}

fn lock(shared: &Mutex<Shared>) -> std::sync::MutexGuard<'_, Shared> {
    shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn converse(
    process: HelperProcess,
    shared: &Mutex<Shared>,
    report: &dyn Fn(HelperEvent),
) -> HelperOutcome {
    let HelperProcess {
        reader,
        writer,
        control,
    } = process;
    {
        let mut shared = lock(shared);
        if shared.stopped {
            control.stop();
        } else {
            shared.writer = Some(writer);
        }
        shared.control = Some(control);
    }
    let outcome = read_events(reader, report);
    // Taken out under the lock first, so a concurrent stop cannot signal a
    // pid that was already reaped.
    let control = {
        let mut shared = lock(shared);
        shared.writer = None;
        shared.control.take()
    };
    if let Some(HelperControl::Child(mut child)) = control {
        let _ = child.wait();
    }
    outcome
}

fn read_events(reader: Box<dyn Read + Send>, report: &dyn Fn(HelperEvent)) -> HelperOutcome {
    let mut reader = BufReader::new(reader);
    loop {
        let mut line = Vec::new();
        match reader
            .by_ref()
            .take(MAX_LINE_BYTES)
            .read_until(b'\n', &mut line)
        {
            Ok(0) => return HelperOutcome::Broken("the helper ended without a result".into()),
            Ok(_) if line.last() == Some(&b'\n') => {
                line.pop();
            }
            Ok(_) => return HelperOutcome::Broken("the helper sent an unfinished line".into()),
            Err(error) => return HelperOutcome::Broken(error.to_string()),
        }
        match parse_line(&line) {
            Some(HelperEvent::Finished(outcome)) => return outcome,
            Some(event) => report(event),
            None => return HelperOutcome::Broken("the helper sent an unknown message".into()),
        }
    }
}

pub(super) fn parse_line(line: &[u8]) -> Option<HelperEvent> {
    match line {
        b"SUCCESS" => return Some(HelperEvent::Finished(HelperOutcome::Success)),
        b"FAILURE" => return Some(HelperEvent::Finished(HelperOutcome::Failure)),
        _ => {}
    }
    let split = line.iter().position(|byte| *byte == b' ');
    let (kind, text) = match split {
        Some(at) => (&line[..at], &line[at + 1..]),
        None => (line, &[][..]),
    };
    let text = unescape(text);
    match kind {
        b"PAM_PROMPT_ECHO_OFF" => Some(HelperEvent::Prompt { echo: false, text }),
        b"PAM_PROMPT_ECHO_ON" => Some(HelperEvent::Prompt { echo: true, text }),
        b"PAM_ERROR_MSG" => Some(HelperEvent::Error(text)),
        b"PAM_TEXT_INFO" => Some(HelperEvent::Info(text)),
        _ => None,
    }
}

/// Undo GLib's `g_strescape`: C escapes and up to three octal digits.
fn unescape(text: &[u8]) -> String {
    let mut plain = Vec::with_capacity(text.len());
    let mut bytes = text.iter().copied().peekable();
    while let Some(byte) = bytes.next() {
        if byte != b'\\' {
            plain.push(byte);
            continue;
        }
        match bytes.next() {
            Some(digit @ b'0'..=b'7') => {
                let mut value = u32::from(digit - b'0');
                for _ in 0..2 {
                    let Some(digit) = bytes.next_if(|byte| (b'0'..=b'7').contains(byte)) else {
                        break;
                    };
                    value = value * 8 + u32::from(digit - b'0');
                }
                plain.push(value as u8);
            }
            Some(b'b') => plain.push(8),
            Some(b'f') => plain.push(12),
            Some(b'n') => plain.push(b'\n'),
            Some(b'r') => plain.push(b'\r'),
            Some(b't') => plain.push(b'\t'),
            Some(b'v') => plain.push(11),
            Some(other) => plain.push(other),
            None => {}
        }
    }
    String::from_utf8_lossy(&plain).into_owned()
}
